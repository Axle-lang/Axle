//! **Invariant**: in a lowered `HirProgram`, every `HirNodeId` is carried by
//! exactly one node.
//!
//! Ten `HirNodeId`-keyed tables on `HirProgram` hold a fact proven about one
//! node — a proven interval, a discharged fault, an inlined ctor site, a
//! call's unwind cleanups. Two nodes sharing an id make each of those answer
//! one node's question with the other's fact, with no diagnostic anywhere.
//!
//! The unit tests in `axle_hir` prove the detector works on hand-built trees.
//! They cannot prove the *pipeline* upholds the invariant: a hand-built tree
//! only ever agrees with the author's model of sema. So this suite runs the
//! real front end and interrogates what it produced, covering the two ways a
//! node id enters the program other than by a plain lowering mint — a subtree
//! cloned by `inline_trivial`, and a stdlib generic body reconstructed by
//! `stdlib_class::instantiate`.

use axle_hir::{duplicate_node_ids, HirFunction, HirProgram};
use axle_lexer::tokenize;
use axle_parser::Parser;
use axle_sema::{analyze_with_opts, AnalyzeOptions};

fn stdlib_metadata() -> &'static axle_hir::stdlib_metadata::StdlibMetadata {
    use std::sync::OnceLock;
    static CELL: OnceLock<axle_hir::stdlib_metadata::StdlibMetadata> = OnceLock::new();
    CELL.get_or_init(|| {
        let mut merged =
            axle_hir::stdlib_metadata::StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA)
                .expect("test harness: stdlib_meta.bin failed to deserialise");
        // Mirror the CLI / LSP merge so the runtime exception roots are
        // visible, matching what a real compilation lowers against.
        if !axle_runtime::RUNTIME_METADATA.is_empty() {
            if let Ok(runtime) =
                axle_hir::stdlib_metadata::StdlibMetadata::decode(axle_runtime::RUNTIME_METADATA)
            {
                let mut modules = runtime.modules;
                modules.extend(std::mem::take(&mut merged.modules));
                merged.modules = modules;
            }
        }
        merged
    })
}

fn lower(src: &str) -> HirProgram {
    let tokens = tokenize(src).expect("lex must succeed for a node-id uniqueness sample");
    let ast = Parser::new(tokens)
        .parse_program()
        .expect("parse must succeed for a node-id uniqueness sample");
    analyze_with_opts(&ast, AnalyzeOptions::with_stdlib(stdlib_metadata()))
        .expect("a node-id uniqueness sample must compile cleanly")
}

fn assert_node_ids_unique(what: &str, src: &str) {
    let program = lower(src);
    let duplicates = duplicate_node_ids(&program);
    assert!(
        duplicates.is_empty(),
        "{what}: {} node id(s) are carried by more than one node, so every \
         HirNodeId-keyed table on HirProgram serves those nodes one another's \
         stamped facts. Offending ids (first 16): {:?}",
        duplicates.len(),
        duplicates.iter().take(16).collect::<Vec<_>>()
    );
}

/// Straight-line arithmetic and a call — the baseline every other case builds
/// on. Nothing here clones a subtree, so a duplicate at this size is a
/// lowering-time collision, not a cloning one.
const STRAIGHT_LINE: &str = r#"
    fn shift(x : i64, by : i64) : i64 {
        let acc : i64 = x;
        acc = acc + by;
        return acc;
    }

    fn main() : i32 {
        let a : i64 = 7;
        let b : i64 = shift(a, 3) * 2;
        return (b - b) as i32;
    }
"#;

/// `twice` is trivial (a single `return <arith leaf>`) and both call sites
/// pass pure arguments, so `inline_trivial` clones its body into each of them
/// and re-stamps the clone. Two call sites, so a refresh that mints nothing —
/// or mints one range for both — collides the two clones with each other.
const TRIVIAL_INLINING: &str = r#"
    fn twice(x : i64) : i64 {
        return x * 2;
    }

    fn main() : i32 {
        let a : i64 = 3;
        let b : i64 = twice(a) + twice(a + 1);
        return (b - b) as i32;
    }
"#;

/// `ArrayList<i32>` is monomorphised from a template body carried in
/// `stdlib_meta.bin`, whose ids belong to the stdlib build's id space, not
/// this program's. Every node of every instantiated method has to be
/// re-stamped from this program's minter or the stdlib's numbering lands on
/// top of the user program's.
const GENERIC_STDLIB_CLASS: &str = r#"
    use std::collections::ArrayList;

    fn main() : i32 {
        let items : ArrayList<i32> = new ArrayList<i32>();
        items.add(4);
        items.add(5);
        return items.size() - 2;
    }
"#;

#[test]
fn test_lowered_program_node_ids_unique_for_straight_line_code() {
    assert_node_ids_unique("straight-line arithmetic and calls", STRAIGHT_LINE);
}

#[test]
fn test_lowered_program_node_ids_unique_across_trivial_inlining() {
    assert_node_ids_unique("a trivial fn inlined at two call sites", TRIVIAL_INLINING);
}

#[test]
fn test_lowered_program_node_ids_unique_across_generic_stdlib_instantiation() {
    assert_node_ids_unique("a monomorphised stdlib generic class", GENERIC_STDLIB_CLASS);
}

/// The negative control, without which the three assertions above could all
/// hold on a detector that walked nothing. Graft a verbatim copy of a lowered
/// body into a second function: every id it carries is then carried twice, so
/// the reported count has to grow. Stated as a delta rather than against an
/// empty baseline, so the control stays meaningful — and green — whatever
/// verdict the assertions above return.
#[test]
fn test_duplicate_node_ids_grows_when_a_body_is_grafted_into_a_second_function() {
    let mut program = lower(STRAIGHT_LINE);
    let before = duplicate_node_ids(&program).len();
    let cloned_body = program
        .functions
        .iter()
        .find(|f| f.name == "main")
        .expect("the sample declares main")
        .body
        .clone();
    program.push_function(HirFunction {
        name: "main_graft".into(),
        body: cloned_body,
        ..Default::default()
    });
    let after = duplicate_node_ids(&program).len();
    assert!(
        after > before,
        "a verbatim second copy of main's body must add collisions: {before} before, \
         {after} after — a detector reporting the same count walked nothing"
    );
}
