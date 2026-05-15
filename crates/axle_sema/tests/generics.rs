//! Sema-only diagnostics for generic-class instantiation.
//!
//! Covers the four failure modes of `try_instantiate`:
//!
//! - Arg-type mismatch on a generic method call.
//! - Arity mismatch on the type-argument list.
//! - `<...>` on a non-generic class.
//! - A type argument with no flat ABI representation.

use axle_lexer::tokenize;
use axle_parser::Parser;
use axle_sema::{analyze_with_opts, AnalyzeOptions, SemanticError};

fn stdlib_metadata() -> &'static axle_hir::stdlib_metadata::StdlibMetadata {
    use std::sync::OnceLock;
    static CELL: OnceLock<axle_hir::stdlib_metadata::StdlibMetadata> = OnceLock::new();
    CELL.get_or_init(|| {
        let mut merged = bincode::deserialize::<axle_hir::stdlib_metadata::StdlibMetadata>(
            axle_stdlib::STDLIB_METADATA,
        )
        .expect("test harness: stdlib_meta.bin failed to deserialise");
        if !axle_runtime::RUNTIME_METADATA.is_empty() {
            if let Ok(runtime) = bincode::deserialize::<axle_hir::stdlib_metadata::StdlibMetadata>(
                axle_runtime::RUNTIME_METADATA,
            ) {
                let mut modules = runtime.modules;
                modules.extend(std::mem::take(&mut merged.modules));
                merged.modules = modules;
            }
        }
        merged
    })
}

fn analyze(src: &str) -> Result<(), Vec<SemanticError>> {
    let tokens = tokenize(src).expect("lex must succeed");
    let program = Parser::new(tokens)
        .parse_program()
        .expect("parse must succeed");
    analyze_with_opts(&program, AnalyzeOptions::with_stdlib(stdlib_metadata()))?;
    Ok(())
}

fn assert_err_contains(errs: &[SemanticError], needle: &str) {
    assert!(
        errs.iter().any(|e| e.message.contains(needle)),
        "expected an error containing {:?}; got: {:?}",
        needle,
        errs.iter().map(|e| e.message.as_str()).collect::<Vec<_>>()
    );
}

#[test]
fn arraylist_i32_add_typechecks() {
    let src = r#"
        use std::collections::ArrayList;
        fn main() : void {
            let l : ArrayList<i32> = new ArrayList<i32>();
            l.add(42);
        }
    "#;
    analyze(src).expect("ArrayList<i32>.add(42) must typecheck");
}

#[test]
fn arraylist_i32_add_wrong_arg_type_rejected() {
    let src = r#"
        fn main() : void {
            let l : ArrayList<i32> = new ArrayList<i32>();
            l.add("foo");
        }
    "#;
    let errs = analyze(src).expect_err("ArrayList<i32>.add(\"foo\") must be rejected");
    // The substituted parameter type is i32; the diagnostic must
    // mention the concrete substitution, not the bare T.
    assert_err_contains(&errs, "i32");
    assert!(
        !errs
            .iter()
            .any(|e| e.message.contains("T0") || e.message.contains("TypeParam")),
        "expected substituted error, not raw TypeParam: {:?}",
        errs.iter().map(|e| e.message.as_str()).collect::<Vec<_>>()
    );
}

#[test]
fn arraylist_arity_mismatch_rejected() {
    let src = r#"
        fn main() : void {
            let l : ArrayList<i32, i64> = new ArrayList<i32, i64>();
        }
    "#;
    let errs = analyze(src).expect_err("two-arg ArrayList must be rejected");
    assert_err_contains(&errs, "ArrayList");
    assert_err_contains(&errs, "1 type argument");
}

#[test]
fn non_generic_class_with_args_rejected() {
    // Console is a built-in non-generic class — instantiating it
    // with type args must surface the "not generic" diagnostic.
    let src = r#"
        fn main() : void {
            let c : Console<i32> = new Console<i32>();
        }
    "#;
    let errs = analyze(src).expect_err("Console<i32> must be rejected");
    assert_err_contains(&errs, "not generic");
}

#[test]
fn arraylist_of_array_rejected_no_flat_abi() {
    // i32[] has no flat ABI representation as a generic type arg.
    let src = r#"
        fn main() : void {
            let l : ArrayList<i32[]> = new ArrayList<i32[]>();
        }
    "#;
    let errs = analyze(src).expect_err("ArrayList<i32[]> must be rejected");
    assert_err_contains(&errs, "flat ABI");
}

#[test]
fn hashmap_string_i64_typechecks() {
    let src = r#"
        use std::collections::HashMap;
        fn main() : void throws NoSuchElementException {
            let m : HashMap<string, i64> = new HashMap<string, i64>();
            m.put("a", 1);
            let v : i64 = m.get("a");
        }
    "#;
    analyze(src).expect("HashMap<string, i64> round-trip must typecheck");
}

#[test]
fn hashmap_arity_mismatch_rejected() {
    let src = r#"
        fn main() : void {
            let m : HashMap<string> = new HashMap<string>();
        }
    "#;
    let errs = analyze(src).expect_err("single-arg HashMap must be rejected");
    assert_err_contains(&errs, "HashMap");
    assert_err_contains(&errs, "2 type argument");
}
