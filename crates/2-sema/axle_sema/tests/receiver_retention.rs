//! One property: **a constructor stamped as keeping no copy of its receiver
//! still keeps none in the body codegen compiles.**
//!
//! `hir_passes::memory::retention` stamps `HirFunction::receiver_retention`
//! before `factory_inline` and `ctor_inline`, and the post-check transforms
//! (`inline_trivial` first) rewrite constructor bodies after it. The escape
//! analysis and the allocation lowering both read the early stamp. That is
//! sound only while no later rewrite makes a contained receiver leave: the
//! lowering frees the block a raising constructor abandons on `Contained`, and
//! a copy of `self` surviving in the final body would then name freed storage.
//!
//! So every `compile_pass` sample is analysed whole, and the receiver walk is
//! run again over the final program. A rewrite that only sharpens the verdict
//! (kept before, contained after) costs a leak on a raising path and is
//! accepted; the other direction fails here.

mod support;

use std::fs;

use axle_hir::Retention;
use axle_hir_facts::ownership::param::receiver::ReceiverWalk;

use axle_sema::{analyze_recovering, AnalyzeOptions};

/// Fewer stamped-contained constructors than this across the corpus means the
/// harness stopped reaching them, and a pass over nothing would read as green.
///
/// It sits just under what the corpus holds, so it is also a tripwire on the
/// verdict itself: a walk that starts reading lent calls as copies moves
/// constructors to kept by the thousand, and every one of them is an object
/// kept off the stack with no holder left to release it.
const CONTAINED_FLOOR: usize = 40_000;

#[test]
fn test_corpus_stamped_contained_constructor_stays_contained_after_transforms() {
    let meta = support::stdlib_metadata();
    let mut contained = 0usize;
    let mut broken = Vec::new();

    for (name, path) in support::collect_samples() {
        if support::expect_pass(&name) != Some(true) {
            continue;
        }
        let Ok(source) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(tokens) = axle_lexer::tokenize(&source) else {
            continue;
        };
        let Ok(program) = axle_parser::parse(tokens) else {
            continue;
        };
        let (hir, _errors) = analyze_recovering(&program, AnalyzeOptions::with_stdlib(&meta));
        let Ok(final_walk) = ReceiverWalk::of(&hir).solve() else {
            broken.push(format!(
                "  {name}: the walk over the final program did not converge"
            ));
            continue;
        };
        for (ctor, after) in final_walk.iter() {
            let f = &hir.functions[ctor.0 as usize];
            if f.receiver_retention != Retention::Contained {
                continue;
            }
            contained += 1;
            if after != Retention::Contained {
                broken.push(format!(
                    "  {name}: `{}` stamped contained, final body {after:?}",
                    f.name
                ));
            }
        }
    }

    assert!(
        contained >= CONTAINED_FLOOR,
        "only {contained} stamped-contained constructors were inspected; the harness \
         no longer reaches the corpus"
    );
    assert!(
        broken.is_empty(),
        "a transform after the retention stamp made a contained receiver leave its \
         constructor; the raising-path release would free storage a copy still names:\n{}",
        broken.join("\n")
    );
}
