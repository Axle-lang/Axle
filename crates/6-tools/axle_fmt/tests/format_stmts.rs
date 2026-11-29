//! Statement-lowering formatter tests (`crates/6-tools/axle_fmt/src/lower/stmts.rs`).
//!
//! Each case asserts the exact formatted output and re-formats it to prove
//! idempotency (`format(format(x)) == format(x)`) — see `tests/format.rs`
//! for the rationale.

use axle_fmt::{format_source, FmtConfig};

fn fmt(src: &str) -> String {
    format_source(src, &FmtConfig::default()).expect("source should format")
}

fn assert_formats(src: &str, expected: &str) {
    let once = fmt(src);
    assert_eq!(once, expected, "first format");
    let twice = fmt(&once);
    assert_eq!(twice, once, "formatting must be idempotent");
}

#[test]
fn test_classic_for_loop_normalises_clause_spacing() {
    assert_formats(
        "fn f() : void { for(var i=0;i<10;i+=1){Console::println(i);} }\n",
        "fn f() : void {\n    for (var i = 0; i < 10; i += 1) {\n        Console::println(i);\n    }\n}\n",
    );
}

#[test]
fn test_for_of_loop_over_identifier_pattern() {
    assert_formats(
        "fn f(nums : i64[3]) : void { for(n of nums){Console::println(n);} }\n",
        "fn f(nums : i64[3]) : void {\n    for (n of nums) {\n        Console::println(n);\n    }\n}\n",
    );
}

#[test]
fn test_for_of_loop_destructures_tuple_pattern() {
    let src = "fn f() : void {\n    let pairs : (i64, i64)[2] = [(1, 2), (3, 4)];\n    for([x,y] of pairs){Console::println(x);}\n}\n";
    let out = fmt(src);
    let expected = "fn f() : void {\n    let pairs : (i64, i64)[2] = [(1, 2), (3, 4)];\n    for ([x, y] of pairs) {\n        Console::println(x);\n    }\n}\n";
    assert_eq!(out, expected);
    assert_eq!(fmt(&out), out, "destructuring for-of is idempotent");
}

#[test]
fn test_while_loop_normalises_condition_spacing() {
    assert_formats(
        "fn f() : void { let y = 0; while(y<10){y=y+1;} }\n",
        "fn f() : void {\n    let y = 0;\n    while (y < 10) {\n        y = y + 1;\n    }\n}\n",
    );
}

#[test]
fn test_do_while_loop_places_condition_after_closing_brace() {
    assert_formats(
        "fn f() : void { let y = 0; do{y=y+1;}while(y<10); }\n",
        "fn f() : void {\n    let y = 0;\n    do {\n        y = y + 1;\n    } while (y < 10);\n}\n",
    );
}

#[test]
fn test_break_and_continue_render_as_bare_keywords() {
    assert_formats(
        "fn f() : void { while(true){break;} while(true){continue;} }\n",
        "fn f() : void {\n    while (true) {\n        break;\n    }\n    while (true) {\n        continue;\n    }\n}\n",
    );
}

#[test]
fn test_defer_statement_keeps_inner_statement_on_same_line() {
    assert_formats(
        "fn f() : void { defer Console::println(\"bye\"); }\n",
        "fn f() : void {\n    defer Console::println(\"bye\");\n}\n",
    );
}

#[test]
fn test_drop_statement_keeps_one_space_before_operand() {
    assert_formats(
        "fn f(p : ptr) : void { drop p; }\n",
        "fn f(p : ptr) : void {\n    drop p;\n}\n",
    );
}

#[test]
fn test_throw_statement_keeps_one_space_before_expression() {
    assert_formats(
        "exception E {}\nfn f() : void ! E { throw new E(); }\n",
        "exception E {}\nfn f() : void ! E {\n    throw new E();\n}\n",
    );
}

#[test]
fn test_super_call_forwards_constructor_args() {
    let out = fmt(
        "class Base { constructor() {} }\nclass Derived extends Base { constructor(){super();} }\n",
    );
    let expected = "class Base {\n    constructor() {}\n}\nclass Derived extends Base {\n    constructor() {\n        super();\n    }\n}\n";
    assert_eq!(out, expected);
    assert_eq!(fmt(&out), out);
}

#[test]
fn test_try_catch_with_multi_type_union() {
    let src =
        "exception A {}\nexception B {}\nfn f() : void { try{risky();}catch e:A|B{handle(e);} }\n";
    let out = fmt(src);
    let expected = "exception A {}\nexception B {}\nfn f() : void {\n    try {\n        risky();\n    } catch e : A | B {\n        handle(e);\n    }\n}\n";
    assert_eq!(out, expected);
    assert_eq!(fmt(&out), out, "multi-catch is idempotent");
}

#[test]
fn test_try_finally_with_no_catch() {
    assert_formats(
        "fn f() : void { try{risky();}finally{cleanup();} }\n",
        "fn f() : void {\n    try {\n        risky();\n    } finally {\n        cleanup();\n    }\n}\n",
    );
}

#[test]
fn test_try_resources_single_binding() {
    let src = "struct File { handle: i32 }\nfn open_file() : File { File{handle:1}; }\nfn f() : void { try(file:File=open_file()){Console::println(\"ok\");} }\n";
    let out = fmt(src);
    let expected = "struct File {\n    handle : i32;\n}\nfn open_file() : File {\n    File { handle: 1 };\n}\nfn f() : void {\n    try (file : File = open_file()) {\n        Console::println(\"ok\");\n    }\n}\n";
    assert_eq!(out, expected);
    assert_eq!(fmt(&out), out, "try-with-resources is idempotent");
}

#[test]
fn test_synchronized_with_lock_expression() {
    assert_formats(
        "fn f(l : Object) : void { synchronized(l){let x=1;} }\n",
        "fn f(l : Object) : void {\n    synchronized (l) {\n        let x = 1;\n    }\n}\n",
    );
}

#[test]
fn test_unsafe_block_wraps_inner_statements() {
    assert_formats(
        "fn f() : void { unsafe{let x=1;} }\n",
        "fn f() : void {\n    unsafe {\n        let x = 1;\n    }\n}\n",
    );
}

#[test]
fn test_if_else_if_else_chain_never_compacts() {
    let out =
        fmt("fn f(x : i32) : i32 { if(x>0){return 1;}else if(x<0){return -1;}else{return 0;} }\n");
    let expected = "fn f(x : i32) : i32 {\n    if (x > 0) {\n        return 1;\n    } else if (x < 0) {\n        return -1;\n    } else {\n        return 0;\n    }\n}\n";
    assert_eq!(out, expected);
    assert_eq!(fmt(&out), out);
}

#[test]
fn test_try_with_no_catch_and_no_finally_is_a_format_error() {
    // The grammar requires at least one `catch` or a `finally`; the
    // formatter must decline rather than emit a truncated `try`.
    let result = format_source(
        "fn f() : void { try { risky(); } }\n",
        &FmtConfig::default(),
    );
    assert!(
        result.is_err(),
        "a try with neither catch nor finally must not format"
    );
}

/// A loop's `@vectorize` / `@unroll` decorator survives formatting.
///
/// The hint is not a general annotation — the parser folds it into a field on
/// the loop statement — so nothing in the annotation path re-emits it, and a
/// renderer that ignores the field drops a directive the back-end acts on. The
/// loop still compiles, and quietly vectorises against the author's
/// instruction. Asserted on all four decorated loop forms, because each one is
/// its own statement variant and a fix applied to one is not applied to the
/// others.
#[test]
fn test_loop_vectorize_and_unroll_decorators_survive() {
    for src in [
        "fn f() : void {\n    @vectorize\n    while (i < n) {\n        g();\n    }\n}\n",
        "fn f() : void {\n    @vectorize(disable)\n    while (i < n) {\n        g();\n    }\n}\n",
        "fn f() : void {\n    @vectorize(width: 8)\n    for (i = 0; i < n; i = i + 1) {\n        g();\n    }\n}\n",
        "fn f() : void {\n    @unroll(4)\n    for (x of xs) {\n        g();\n    }\n}\n",
    ] {
        let out = fmt(src);
        let decorator = src.trim_start().lines().nth(1).unwrap_or("").trim();
        assert!(
            out.contains(decorator),
            "the loop decorator {decorator} must survive formatting: {out}"
        );
        assert_eq!(fmt(&out), out, "the decorated loop is idempotent");
    }
}

/// A block comment with code after it on its line leads that code, so a blank
/// line below the statement does not detach the comment from it.
#[test]
fn test_block_comment_with_code_after_it_stays_attached() {
    let src = "fn g() : void {\n    /* why */ foo();\n\n    bar();\n}\n";
    let once = fmt(src);
    assert_eq!(
        once,
        "fn g() : void {\n    /* why */\n    foo();\n\n    bar();\n}\n"
    );
    assert_eq!(fmt(&once), once);
}
