//! A call through a trait-typed receiver is a producer only when **every**
//! implementer hands its result over — and the element store that displaces a
//! child releases it on that verdict alone.
//!
//! The freshness verdict is per `FunctionId`, and a `TraitMethod` target names
//! none: the receiver's run-time `__type_id` picks the body.
//! `program/callee_returns.rs` closes that set with the dispatch rows and
//! answers the weakest verdict among the bodies a call may reach. The sample
//! pairs the two directions in one program: `Maker.make` is implemented by a
//! class that builds a fresh object on every path, and `Recycler.reuse` by one
//! that hands back a cell it still owns.
//!
//! Read on the **HIR**, not the IR: the reclaim is a `ReclaimSlot` statement
//! sema chose to splice, and by the time it is IR it is a call the destructor's
//! own release of the same slot also makes. The `-O3` module inlines these
//! bodies into `main`, where a count answers nothing.
//!
//! Both assertions are the same property in opposite directions, and the sample
//! carries both so neither can pass alone: with the trait call judged as one
//! unresolved target, `Holder` stops releasing (the leak this guards); with the
//! join skipped, `Aliased` starts releasing the cell `Shelf` still owns (a
//! double free).

use super::support::{emit_hir, workspace_root};

const SAMPLE: &str =
    "tests/samples/compile_pass/memory/trait_producer_store_releases_the_displaced_child.axle";

/// The reclaim statement as the HIR dump prints an element store whose value is
/// a trait-typed object.
const RECLAIM: &str = "reclaim_slot(self.field#1[0]) [trait_object];";

/// The body of one function in the dump, by the name the dump prints.
///
/// Scoped rather than searched flat: another class in the same program does
/// carry the statement, so a whole-dump `contains` would answer "yes" on a
/// program where the store under test reclaimed nothing.
fn body_of<'a>(hir: &'a str, name: &str) -> &'a str {
    let needle = format!(" {name} {{");
    let start = hir
        .find(&needle)
        .unwrap_or_else(|| panic!("no `{name}` in the HIR dump:\n{hir}"));
    let rest = &hir[start..];
    let end = rest.find("\n    },").map(|i| i + 6).unwrap_or(rest.len());
    &rest[..end]
}

/// Every `Maker` implementer builds its result, so the trait call hands the
/// caller a fresh object and the store that displaces the previous child
/// releases it.
#[test]
fn trait_producer_store_releases_the_displaced_child() {
    let hir =
        emit_hir(&workspace_root().join(SAMPLE)).expect("HIR emit for the trait producer sample");
    for name in ["Holder::__ctor", "Holder.sync"] {
        let body = body_of(&hir, name);
        assert!(
            body.contains(RECLAIM),
            "`{name}` stores the result of a trait call whose every implementer \
             returns a fresh object, so the displaced child must be released — \
             without it every rebuild leaks a widget:\n{body}"
        );
    }
}

/// One implementer hands back a cell it still owns, so the whole trait call is
/// unproven and the store must release nothing.
#[test]
fn aliasing_trait_implementer_keeps_the_store_from_releasing() {
    let hir =
        emit_hir(&workspace_root().join(SAMPLE)).expect("HIR emit for the trait producer sample");
    for name in ["Aliased::__ctor", "Aliased.sync"] {
        let body = body_of(&hir, name);
        assert!(
            !body.contains("reclaim_slot"),
            "`{name}` stores the result of a trait call one implementer answers \
             with a cell it still owns; releasing the displaced child would \
             free what that owner releases too:\n{body}"
        );
    }
}
