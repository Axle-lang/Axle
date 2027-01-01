//! Each test writes the functions out and names the one it asks about: `subject`.

/// The declarations the fixtures share.
const SHARED: &str = r#"
class Page { pub(file) title : string; Page(title : string) { self.title = title; } }
fn made(p : Shared<Page>) : string { return "n" + p.title; }
fn read(p : Shared<Page>) : string { return p.title; }
fn same(s : string) : string { return s; }
fn numbered(n : i32) : string { return "v" + n.toString(); }
fn main() : i32 { return 0; }
"#;

/// Whether the caller of `subject` releases the text it returns.
fn hands_its_text_over(functions: &str) -> bool {
    let program = crate::tests::analyze_code_uninlined(&format!("{SHARED}{functions}"));
    let mut declared = program.functions.iter();
    let subject = declared.find(|f| f.name == "subject");
    subject
        .expect("the fixture declares `subject`")
        .returns_owned_string
}

#[track_caller]
fn assert_owned(functions: &str) {
    assert!(hands_its_text_over(functions), "owned:\n{functions}");
}

#[track_caller]
fn assert_not_owned(functions: &str) {
    assert!(!hands_its_text_over(functions), "not owned:\n{functions}");
}

#[test]
fn test_returns_owned_string_text_made_here_is_owned() {
    assert_owned(r#"fn subject(s : string) : string { return s + "!"; }"#);
    assert_owned(r#"fn subject() : string { return "hi"; }"#);
    assert_owned(r#"fn subject(s : string) : string { let t = s + "!"; return t; }"#);
}

/// The owner of a borrowed text still releases it, under whatever name it is returned.
#[test]
fn test_returns_owned_string_borrowed_text_is_not_owned() {
    assert_not_owned("fn subject(s : string) : string { return s; }");
    assert_not_owned("fn subject(s : string) : string { let t : string = s; return t; }");
    assert_not_owned("fn subject(p : Shared<Page>) : string { return p.title; }");
}

/// One borrowed path is enough: the caller cannot tell which one ran.
#[test]
fn test_returns_owned_string_one_borrowed_path_is_not_owned() {
    assert_not_owned(
        r#"fn subject(s : string, k : i32) : string {
    if (k > 0) { return s; }
    return s + "!";
}"#,
    );
    assert_not_owned(r#"fn subject(s : string, k : i32) : string { return k > 0 ? s : s + "!"; }"#);
}

#[test]
fn test_returns_owned_string_call_hands_on_what_its_callee_does() {
    assert_owned("fn subject(p : Shared<Page>) : string { return made(p); }");
    assert_not_owned("fn subject(p : Shared<Page>) : string { return read(p); }");
}

/// Neither ever returns, so no text contradicts the stamp and no caller reads it.
#[test]
fn test_returns_owned_string_functions_that_never_return_keep_the_stamp() {
    assert_owned(
        "fn subject(n : i32) : string { return other(n); }
fn other(n : i32) : string { return subject(n); }",
    );
}

/// A function that returns its own result is judged by its other paths.
#[test]
fn test_returns_owned_string_recursion_is_judged_by_its_other_paths() {
    assert_owned(
        r#"fn subject(n : i32) : string {
    if (n == 0) { return numbered(n); }
    return subject(n - 1);
}"#,
    );
    assert_owned(
        r#"fn subject(n : i32) : string {
    if (n == 0) { return "x"; }
    return subject(n - 1) + "y";
}"#,
    );
    assert_owned(
        r#"fn subject(n : i32) : string {
    if (n == 0) { return numbered(n); }
    let inner : string = subject(n - 1);
    return inner;
}"#,
    );
    assert_not_owned(
        "fn subject(p : Shared<Page>, n : i32) : string {
    if (n == 0) { return p.title; }
    return subject(p, n - 1);
}",
    );
    assert_not_owned(
        "fn subject(s : string, n : i32) : string {
    if (n == 0) { return s; }
    if (n == 1) { return numbered(n); }
    return subject(s, n - 1);
}",
    );
}

/// A borrowed text on one function of a cycle reaches every function of it.
#[test]
fn test_returns_owned_string_borrowed_text_falls_around_a_whole_cycle() {
    let ring = |last: &str| {
        format!(
            "fn subject(p : Shared<Page>, n : i32) : string {{
    if (n == 0) {{ return numbered(n); }}
    return second(p, n - 1);
}}
fn second(p : Shared<Page>, n : i32) : string {{
    if (n == 0) {{ return numbered(n); }}
    return third(p, n - 1);
}}
fn third(p : Shared<Page>, n : i32) : string {{
    if (n == 0) {{ return {last}; }}
    return subject(p, n - 1);
}}"
        )
    };
    assert_owned(&ring("made(p)"));
    assert_not_owned(&ring("p.title"));
}

/// A local written again holds its own text only when every store puts one there.
#[test]
fn test_returns_owned_string_local_written_again() {
    assert_owned(
        r#"fn subject(n : i32) : string {
    var s : string = "x";
    for (i of 0..n) { s = s + "y"; }
    return s;
}"#,
    );
    assert_not_owned(
        r#"fn subject(s : string) : string {
    var t : string = s + "b";
    t = s;
    return t;
}"#,
    );
}

/// A second name does not copy: a store may release the text it still holds.
#[test]
fn test_returns_owned_string_second_name_of_an_accumulator_is_not_owned() {
    assert_not_owned(
        r#"fn subject(n : i32) : string {
    var s : string = "x";
    for (i of 0..n) { s = s + "y"; }
    var t : string = s;
    return t;
}"#,
    );
}

/// An `own` text handed straight back is the caller's own coming home. Copied into a local
/// that changes, it may be another one.
#[test]
fn test_returns_owned_string_own_parameter() {
    assert_owned("fn subject(own s : string) : string { return s; }");
    assert_not_owned(
        r#"fn subject(own s : string) : string {
    var t = s;
    t = t + "!";
    return t;
}"#,
    );
}

/// What a task made belongs to whoever awaits it, named first or not.
#[test]
fn test_returns_owned_string_awaited_task() {
    assert_owned("fn subject(n : i32) : string { return await spawn numbered(n); }");
    assert_owned("fn subject(n : i32) : string { let h = spawn numbered(n); return await h; }");
    assert_owned(
        "fn subject(n : i32) : string {
    let h = spawn numbered(n);
    let s : string = await h;
    return s;
}",
    );
    assert_not_owned("fn subject(s : string) : string { return await spawn same(s); }");
}

/// A function that returns a task hands over the text the task made, and so does the function
/// that awaits it.
#[test]
fn test_returns_owned_string_task_launched_by_a_callee() {
    let launched = |launch: &str| format!("(p : Shared<Page>) : Future<string> {{ {launch} }}");
    let awaiting = "fn subject(p : Shared<Page>) : string { return await start(p); }";

    for launch in ["return spawn made(p);", "let f = spawn made(p); return f;"] {
        assert_owned(&format!("fn subject{}", launched(launch)));
        assert_owned(&format!("fn start{} {awaiting}", launched(launch)));
    }
    for launch in ["return spawn read(p);", "let f = spawn read(p); return f;"] {
        assert_not_owned(&format!("fn subject{}", launched(launch)));
        assert_not_owned(&format!("fn start{} {awaiting}", launched(launch)));
    }
}
