//! Folding by need — [`crate::module::fold::link_needed`].
//!
//! The contract is that the module a fold by need leaves is the module a whole
//! fold leaves once the symbols nothing reaches are dropped: the same symbols,
//! laid out in the same order. Each test below builds a blob whose creation
//! order the chase of references would *not* reproduce on its own, so a fold
//! that forgot to restore the order, or restored it from the wrong positions,
//! fails here rather than in a byte comparison of a whole executable.

use inkwell::memory_buffer::MemoryBuffer;

use crate::ir::Context;
use crate::module::fold::link::{link_bitcode_module, ModuleLinkError};
use crate::module::fold::link_needed::{bitcode_in_creation_order, link_bitcodes_by_need};
use crate::module::Module;

/// The blob: `unused` is named by nothing the destination holds and calls
/// `helper`; `first` calls `helper` too; `second` is called directly. A whole
/// fold creates `helper` while chasing `unused`, before `first` — so its
/// creation order is `unused`, `helper`, `first`, `second`, where a chase from
/// the destination alone reaches `first` before `helper`.
const BLOB_IR: &str = "\
@.str = private constant [2 x i8] c\"a\\00\"\n\
@.str.other = private constant [2 x i8] c\"b\\00\"\n\
define i64 @unused() {\n  %v = call i64 @helper()\n  ret i64 %v\n}\n\
define ptr @first() {\n  %v = call i64 @helper()\n  ret ptr @.str\n}\n\
define i64 @helper() {\n  ret i64 1\n}\n\
define ptr @second() {\n  ret ptr @.str.other\n}\n";

/// The destination: calls `second` before `first`, so a fold by need chases
/// `second` first — the opposite of the blob's order — and holds a private
/// global under the blob's own local name.
const DEST_IR: &str = "\
@.str = private constant [2 x i8] c\"z\\00\"\n\
declare ptr @first()\n\
declare ptr @second()\n\
define ptr @caller() {\n  %b = call ptr @second()\n  %a = call ptr @first()\n  ret ptr @.str\n}\n";

/// `ir` as bitcode, NUL-terminated as every real producer leaves it.
fn ir_bitcode(ctx: &Context, ir: &str) -> Vec<u8> {
    let mut text = ir.as_bytes().to_vec();
    text.push(0);
    let buf = MemoryBuffer::create_from_memory_range_copy(&text, "test");
    let mut bytes = ctx
        .llvm()
        .create_module_from_ir(buf)
        .expect("the test IR is well formed")
        .write_bitcode_to_memory()
        .as_slice()
        .to_vec();
    if bytes.last() != Some(&0) {
        bytes.push(0);
    }
    bytes
}

/// A module holding `ir`.
fn parse<'ctx>(ctx: &'ctx Context, ir: &str) -> Module<'ctx> {
    let module = ctx.open_module("test");
    link_bitcode_module(&module, ctx, &ir_bitcode(ctx, ir), "test").expect("the test IR links");
    module
}

/// `ir` as a blob written in creation order, the way the stdlib build writes one.
fn blob(ctx: &Context, ir: &str) -> Vec<u8> {
    bitcode_in_creation_order(ctx, "blob", &ir_bitcode(ctx, ir))
        .expect("a well-formed blob refolds")
}

fn defined_functions(m: &Module<'_>) -> Vec<String> {
    m.llvm()
        .get_functions()
        .filter(|f| f.count_basic_blocks() > 0)
        .map(|f| f.get_name().to_string_lossy().into_owned())
        .collect()
}

fn globals(m: &Module<'_>) -> Vec<String> {
    m.llvm()
        .get_globals()
        .map(|g| g.get_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn test_link_bitcodes_by_need_lays_the_reached_symbols_out_in_blob_order() {
    let ctx = Context::new();
    let bc = blob(&ctx, BLOB_IR);
    let dest = parse(&ctx, DEST_IR);
    let fold = link_bitcodes_by_need(&dest, &[&bc], &[])
        .expect("the blob reads")
        .expect("a blob of plain external and private symbols folds by need");
    fold.finish().expect("the order is restored");
    assert_eq!(
        defined_functions(&dest),
        ["caller", "helper", "first", "second"],
        "`unused` is never read, and the rest follow the blob, not the chase"
    );
    let gs = globals(&dest);
    assert_eq!(
        gs.len(),
        3,
        "the destination's global and both blob globals: {gs:?}"
    );
    assert_eq!(gs[0], ".str", "the destination keeps its own name");
}

#[test]
fn test_link_bitcodes_by_need_matches_the_whole_fold_on_what_it_keeps() {
    let ctx = Context::new();
    let bc = blob(&ctx, BLOB_IR);
    let by_need = parse(&ctx, DEST_IR);
    link_bitcodes_by_need(&by_need, &[&bc], &[])
        .expect("the blob reads")
        .expect("folds by need")
        .finish()
        .expect("the order is restored");
    let whole = parse(&ctx, DEST_IR);
    link_bitcode_module(&whole, &ctx, &bc, "blob").expect("the whole fold links");
    let kept: Vec<String> = defined_functions(&whole)
        .into_iter()
        .filter(|name| name != "unused")
        .collect();
    assert_eq!(defined_functions(&by_need), kept);
}

#[test]
fn test_link_bitcodes_by_need_folds_a_kept_symbol_nothing_reaches() {
    let ctx = Context::new();
    let bc = blob(&ctx, BLOB_IR);
    let dest = parse(&ctx, DEST_IR);
    link_bitcodes_by_need(&dest, &[&bc], &["unused"])
        .expect("the blob reads")
        .expect("folds by need")
        .finish()
        .expect("the order is restored");
    assert_eq!(
        defined_functions(&dest),
        ["caller", "unused", "helper", "first", "second"]
    );
}

#[test]
fn test_link_bitcodes_by_need_declines_a_weak_symbol_and_leaves_the_module_alone() {
    let ctx = Context::new();
    let bc = blob(&ctx, "define weak i64 @w() {\n  ret i64 0\n}\n");
    let dest = parse(&ctx, DEST_IR);
    let before = dest.ir_text();
    let fold = link_bitcodes_by_need(&dest, &[&bc], &[]).expect("the blob reads");
    assert!(
        fold.is_none(),
        "a weak definition could be kept differently"
    );
    assert_eq!(dest.ir_text(), before);
}

/// A blob that does not read as bitcode is a parse failure, and the message
/// names which blob of the list it was.
#[test]
fn test_link_bitcodes_by_need_unreadable_blob_is_a_parse_error_naming_it() {
    let ctx = Context::new();
    let good = blob(&ctx, BLOB_IR);
    let garbage = [0x5au8; 16];
    let dest = parse(&ctx, DEST_IR);
    let outcome = link_bitcodes_by_need(&dest, &[&good, &garbage], &[]).map(|fold| fold.is_some());
    match outcome {
        Err(ModuleLinkError::Parse(why)) => assert!(why.contains("#1"), "{why}"),
        Err(other) => panic!("an unreadable blob is a parse failure, got {other:?}"),
        Ok(_) => panic!("an unreadable blob must not fold"),
    }
}

#[test]
fn test_link_bitcodes_by_need_refuses_a_later_fold_naming_an_unreached_definition() {
    let ctx = Context::new();
    let bc = blob(&ctx, BLOB_IR);
    let dest = parse(&ctx, DEST_IR);
    let fold = link_bitcodes_by_need(&dest, &[&bc], &[])
        .expect("the blob reads")
        .expect("folds by need");
    // A later fold — the shape the native leaves take — that calls `unused`,
    // which the blob defines and the fold by need never read.
    let later = parse(
        &ctx,
        "declare i64 @unused()\ndefine i64 @leaf() {\n  %v = call i64 @unused()\n  ret i64 %v\n}\n",
    )
    .bitcode();
    link_bitcode_module(&dest, &ctx, &later, "later").expect("the later fold links");
    assert!(
        fold.finish().is_err(),
        "a declaration the whole fold would have resolved in-module must not pass silently"
    );
}

#[test]
fn test_link_bitcodes_by_need_refuses_a_later_blob_naming_an_unreached_definition() {
    let ctx = Context::new();
    let first = blob(&ctx, BLOB_IR);
    // The second blob's reached body calls `unused`, which the first blob
    // defines and nothing else reaches: by the time the second blob is read,
    // the first one is consumed, so the declaration is created inside the
    // fold rather than after it.
    let second = blob(
        &ctx,
        "declare i64 @unused()\ndefine i64 @rt() {\n  %v = call i64 @unused()\n  ret i64 %v\n}\n",
    );
    let dest = parse(
        &ctx,
        "declare i64 @rt()\ndefine i64 @main2() {\n  %v = call i64 @rt()\n  ret i64 %v\n}\n",
    );
    let fold = link_bitcodes_by_need(&dest, &[&first, &second], &[])
        .expect("the blobs read")
        .expect("folds by need");
    assert!(
        fold.finish().is_err(),
        "a whole fold holds `unused`'s body; the fold by need must not leave it declared"
    );
}
