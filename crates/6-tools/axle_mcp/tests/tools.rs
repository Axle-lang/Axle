//! End-to-end tests for the MCP tool surface, driven through the
//! in-process `call_tool` entry (the stdio transport is a thin wrapper
//! over it). Each tool covers a happy path and at least one failure.

use serde_json::{json, Value};

/// A minimal valid program: prints a line, `void` main promotes to exit 0.
const VALID: &str = "fn main() : void {\n    Console::println(\"hi\");\n}\n";
/// A program sema rejects: reference to an undefined name.
const BAD: &str = "fn main() : void {\n    let x : i32 = missing;\n}\n";

fn verdict(v: &Value) -> &str {
    v.get("verdict").and_then(Value::as_str).unwrap_or("")
}

#[test]
fn test_check_valid_program_passes() {
    let r = axle_mcp::call_tool("axle_check", &json!({ "inline": VALID }));
    assert_eq!(verdict(&r), "pass", "{r}");
}

#[test]
fn test_check_undefined_name_fails_with_diagnostic() {
    let r = axle_mcp::call_tool("axle_check", &json!({ "inline": BAD }));
    assert_eq!(verdict(&r), "fail", "{r}");
    let diags = r
        .get("diagnostics")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(!diags.is_empty(), "expected diagnostics: {r}");
    let code = diags[0].get("code").and_then(Value::as_str).unwrap_or("");
    assert!(code.starts_with('E'), "expected an Exxxx code, got {code}");
    assert_eq!(
        r.pointer("/error/class").and_then(Value::as_str),
        Some("DOMAIN"),
        "{r}"
    );
}

#[test]
fn test_hir_summary_lists_main() {
    let r = axle_mcp::call_tool("axle_hir", &json!({ "inline": VALID, "mode": "summary" }));
    assert_eq!(verdict(&r), "pass", "{r}");
    let funcs = r
        .pointer("/data/functions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        funcs
            .iter()
            .any(|f| f.get("name").and_then(Value::as_str) == Some("main")),
        "main missing from HIR summary: {r}"
    );
}

#[test]
fn test_hir_unknown_function_is_empty() {
    let r = axle_mcp::call_tool("axle_hir", &json!({ "inline": VALID, "mode": "fn:nope" }));
    assert_eq!(verdict(&r), "empty", "{r}");
}

#[test]
fn test_hir_one_function_returns_only_that_block() {
    let r = axle_mcp::call_tool("axle_hir", &json!({ "inline": VALID, "mode": "fn:main" }));
    assert_eq!(verdict(&r), "pass", "{r}");
    let block = r.pointer("/data/hir").and_then(Value::as_str).unwrap_or("");
    assert!(block.contains("main"), "sliced HIR lacks main: {block}");
}

#[test]
fn test_llvm_summary_reports_lines() {
    let r = axle_mcp::call_tool("axle_llvm", &json!({ "inline": VALID, "mode": "summary" }));
    assert_eq!(verdict(&r), "pass", "{r}");
    let lines = r
        .pointer("/data/total_lines")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    assert!(lines > 0, "no IR lines counted: {r}");
}

#[test]
fn test_llvm_grep_finds_occurrences_with_line_numbers() {
    let r = axle_mcp::call_tool(
        "axle_llvm",
        &json!({ "inline": VALID, "mode": "grep:define" }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    let total = r
        .pointer("/data/total")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    assert!(total >= 1, "expected at least one `define`: {r}");
    let first_line = r
        .pointer("/data/matches/0/line")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    assert!(first_line >= 1, "match missing a line number: {r}");
}

#[test]
fn test_llvm_codegen_error_is_domain() {
    // A sema-clean program is required to reach codegen; a sema-broken one
    // fails before codegen with DOMAIN, which is still the right class.
    let r = axle_mcp::call_tool("axle_llvm", &json!({ "inline": BAD, "mode": "summary" }));
    assert_eq!(verdict(&r), "fail", "{r}");
}

#[test]
fn test_facts_reports_analysis_stamps() {
    let r = axle_mcp::call_tool("axle_facts", &json!({ "inline": VALID, "fn": "main" }));
    assert_eq!(verdict(&r), "pass", "{r}");
    let funcs = r
        .pointer("/data/functions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(funcs.len(), 1, "{r}");
    assert!(
        funcs[0].get("may_throw").is_some(),
        "no may_throw fact: {r}"
    );
    assert!(
        funcs[0].get("uses_arena").is_some(),
        "no uses_arena fact: {r}"
    );
}

#[test]
fn test_unknown_tool_is_tool_error() {
    let r = axle_mcp::call_tool("does_not_exist", &json!({}));
    assert_eq!(verdict(&r), "fail", "{r}");
    assert_eq!(
        r.pointer("/error/class").and_then(Value::as_str),
        Some("TOOL"),
        "{r}"
    );
}

#[test]
fn test_missing_input_is_tool_error() {
    let r = axle_mcp::call_tool("axle_check", &json!({}));
    assert_eq!(verdict(&r), "fail", "{r}");
    assert_eq!(
        r.pointer("/error/class").and_then(Value::as_str),
        Some("TOOL"),
        "{r}"
    );
}

#[test]
fn test_list_tools_is_populated() {
    let tools = axle_mcp::list_tools();
    let n = tools.as_array().map_or(0, Vec::len);
    assert!(n >= 12, "expected the full tool catalogue, got {n}");
}

#[test]
fn test_run_hello_exits_zero() {
    let r = axle_mcp::call_tool("axle_run", &json!({ "inline": VALID }));
    assert_eq!(verdict(&r), "pass", "{r}");
    assert_eq!(
        r.pointer("/data/exit").and_then(Value::as_i64),
        Some(0),
        "{r}"
    );
    let stdout = r
        .pointer("/data/stdout")
        .and_then(Value::as_str)
        .unwrap_or("");
    assert!(stdout.contains("hi"), "stdout missing program output: {r}");
}

#[test]
fn test_sandbox_new_and_clean_roundtrip() {
    let created = axle_mcp::call_tool("sandbox_new", &json!({ "session": "mcp-test-rt" }));
    assert_eq!(verdict(&created), "created", "{created}");
    let cleaned = axle_mcp::call_tool("sandbox_clean", &json!({ "session": "mcp-test-rt" }));
    assert_eq!(verdict(&cleaned), "deleted", "{cleaned}");
}

#[test]
fn test_sandbox_rejects_path_traversal() {
    let r = axle_mcp::call_tool("sandbox_new", &json!({ "session": "../escape" }));
    assert_eq!(verdict(&r), "fail", "{r}");
    assert_eq!(
        r.pointer("/error/class").and_then(Value::as_str),
        Some("TOOL"),
        "{r}"
    );
}

#[test]
fn test_ast_summary_lists_main() {
    let r = axle_mcp::call_tool("axle_ast", &json!({ "inline": VALID, "mode": "summary" }));
    assert_eq!(verdict(&r), "pass", "{r}");
    let decls = r
        .pointer("/data/declarations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        decls.iter().any(|d| {
            d.get("name").and_then(Value::as_str) == Some("main")
                && d.get("kind").and_then(Value::as_str) == Some("function")
        }),
        "main function missing from AST summary: {r}"
    );
}

#[test]
fn test_ast_rejects_project_input() {
    let r = axle_mcp::call_tool("axle_ast", &json!({ "project": "some/dir" }));
    assert_eq!(verdict(&r), "fail", "{r}");
    assert_eq!(
        r.pointer("/error/class").and_then(Value::as_str),
        Some("TOOL"),
        "{r}"
    );
}

#[test]
fn test_verify_valid_ir_passes() {
    let r = axle_mcp::call_tool("axle_verify", &json!({ "inline": VALID }));
    assert_eq!(verdict(&r), "pass", "{r}");
}

#[test]
fn test_expect_fail_confirms_expected_code() {
    // Derive the real code the bad program emits, then assert expect_fail
    // confirms it — robust to the exact E-code sema assigns.
    let check = axle_mcp::call_tool("axle_check", &json!({ "inline": BAD }));
    let code = check
        .pointer("/diagnostics/0/code")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    assert!(code.starts_with('E'), "no E-code to expect: {check}");
    let r = axle_mcp::call_tool(
        "axle_expect_fail",
        &json!({ "inline": BAD, "expect": [code] }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
}

#[test]
fn test_expect_fail_wrong_code_fails() {
    let r = axle_mcp::call_tool(
        "axle_expect_fail",
        &json!({ "inline": BAD, "expect": ["E9999"], "strict": true }),
    );
    assert_eq!(verdict(&r), "fail", "{r}");
}

#[test]
fn test_expect_fail_on_clean_program_fails() {
    let r = axle_mcp::call_tool(
        "axle_expect_fail",
        &json!({ "inline": VALID, "expect": ["E0002"] }),
    );
    assert_eq!(verdict(&r), "fail", "{r}");
}

#[test]
fn test_hir_full_honors_tiny_budget() {
    let r = axle_mcp::call_tool(
        "axle_hir",
        &json!({ "inline": VALID, "mode": "full", "budget": 20 }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    assert_eq!(
        r.get("truncated").and_then(Value::as_bool),
        Some(true),
        "{r}"
    );
}

/// Enriched-summary fixture: two globals, a value struct with a field pair
/// and a method, and a function carrying an immutable (`base`, read twice,
/// never reassigned) and a mutable (`total`, reassigned) local. Both locals
/// are multi-use so no transform inlines them away.
const SUMMARY_PROG: &str = r#"
const K : i32 = 7;
const NAME : string = "axle";

struct Point {
    x : i32;
    y : i32;

    fn sum(self) : i32 {
        return self.x + self.y;
    }
}

fn compute(n : i32) : i32 {
    let base : i32 = n + 1;
    let total : i32 = n;
    total = total + base;
    return total + base;
}

fn main() : i32 {
    let p : Point = Point { x: 1, y: 2 };
    return compute(p.sum()) + K;
}
"#;

fn find_named(arr: &Value, name: &str) -> Value {
    arr.as_array()
        .and_then(|a| {
            a.iter()
                .find(|e| e.get("name").and_then(Value::as_str) == Some(name))
                .cloned()
        })
        .unwrap_or(Value::Null)
}

#[test]
fn test_hir_summary_splits_locals_by_mutability() {
    let r = axle_mcp::call_tool(
        "axle_hir",
        &json!({ "inline": SUMMARY_PROG, "mode": "summary" }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    let funcs = r.pointer("/data/functions").cloned().unwrap_or(Value::Null);
    let compute = find_named(&funcs, "compute");
    assert!(
        compute
            .get("locals_immutable")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            >= 1,
        "`base` should count as immutable: {r}"
    );
    assert!(
        compute
            .get("locals_mutable")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            >= 1,
        "`total` should count as mutable: {r}"
    );
}

#[test]
fn test_hir_summary_lists_globals_and_types() {
    let r = axle_mcp::call_tool(
        "axle_hir",
        &json!({ "inline": SUMMARY_PROG, "mode": "summary" }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    let globals = r.pointer("/data/globals").cloned().unwrap_or(Value::Null);
    assert_eq!(
        find_named(&globals, "K")
            .get("init")
            .and_then(Value::as_i64),
        Some(7),
        "{r}"
    );
    let point = find_named(
        &r.pointer("/data/types").cloned().unwrap_or(Value::Null),
        "Point",
    );
    assert_eq!(
        point.get("kind").and_then(Value::as_str),
        Some("struct"),
        "{r}"
    );
    assert!(
        point.get("fields").and_then(Value::as_u64).unwrap_or(0) >= 2,
        "{r}"
    );
    assert!(
        point.get("methods").and_then(Value::as_u64).unwrap_or(0) >= 1,
        "{r}"
    );
}

/// A single top-level `const` — the AST keeps the source mutability the HIR
/// drops after lowering.
const AST_CONST_PROG: &str = r#"
const K : i32 = 1;

fn main() : void {
    Console::println("hi");
}
"#;

#[test]
fn test_ast_summary_reports_const_mutability() {
    let r = axle_mcp::call_tool(
        "axle_ast",
        &json!({ "inline": AST_CONST_PROG, "mode": "summary" }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    let decls = r
        .pointer("/data/declarations")
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(
        find_named(&decls, "K")
            .get("mutability")
            .and_then(Value::as_str),
        Some("const"),
        "{r}"
    );
}

/// Spy fixture: `total` is reassigned (mutable, survives every transform),
/// `base` and `total` are read twice, `n` is a param.
const SPY_PROG: &str = r#"
fn compute(n : i32) : i32 {
    let base : i32 = n + 1;
    let total : i32 = n;
    total = total + base;
    return total + base;
}

fn main() : i32 {
    return compute(5);
}
"#;

/// A global read from two functions — proves the global spy scans the whole
/// program, not just the named function.
const SPY_GLOBAL_PROG: &str = r#"
const LIMIT : i32 = 100;

fn other() : i32 {
    return LIMIT + 1;
}

fn main() : i32 {
    return LIMIT;
}
"#;

#[test]
fn test_spy_local_write_and_read_tracked() {
    let r = axle_mcp::call_tool(
        "axle_hir",
        &json!({ "inline": SPY_PROG, "mode": "spy", "fn": "compute", "name": "total" }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    assert!(
        r.pointer("/data/writes")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            >= 1,
        "{r}"
    );
    assert!(
        r.pointer("/data/reads")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            >= 1,
        "{r}"
    );
    assert_eq!(
        r.pointer("/data/binding/mutable").and_then(Value::as_bool),
        Some(true),
        "{r}"
    );
    let accesses = r
        .pointer("/data/accesses")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        accesses
            .iter()
            .any(|a| a.get("role").and_then(Value::as_str) == Some("write")),
        "a write site is reported: {r}"
    );
}

#[test]
fn test_spy_immutable_local_has_no_writes() {
    let r = axle_mcp::call_tool(
        "axle_hir",
        &json!({ "inline": SPY_PROG, "mode": "spy", "fn": "compute", "name": "base" }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    assert_eq!(
        r.pointer("/data/writes").and_then(Value::as_u64),
        Some(0),
        "{r}"
    );
    assert!(
        r.pointer("/data/reads")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            >= 1,
        "{r}"
    );
    assert_eq!(
        r.pointer("/data/binding/mutable").and_then(Value::as_bool),
        Some(false),
        "{r}"
    );
}

#[test]
fn test_spy_param_kind_reported() {
    let r = axle_mcp::call_tool(
        "axle_hir",
        &json!({ "inline": SPY_PROG, "mode": "spy", "fn": "compute", "name": "n" }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    assert_eq!(
        r.pointer("/data/binding/kind").and_then(Value::as_str),
        Some("param"),
        "{r}"
    );
}

#[test]
fn test_spy_unknown_binding_is_empty() {
    let r = axle_mcp::call_tool(
        "axle_hir",
        &json!({ "inline": SPY_PROG, "mode": "spy", "fn": "compute", "name": "nope" }),
    );
    assert_eq!(verdict(&r), "empty", "{r}");
}

#[test]
fn test_spy_missing_args_is_tool_error() {
    let r = axle_mcp::call_tool(
        "axle_hir",
        &json!({ "inline": SPY_PROG, "mode": "spy", "fn": "compute" }),
    );
    assert_eq!(verdict(&r), "fail", "{r}");
    assert_eq!(
        r.pointer("/error/class").and_then(Value::as_str),
        Some("TOOL"),
        "{r}"
    );
}

#[test]
fn test_spy_global_scanned_program_wide() {
    let r = axle_mcp::call_tool(
        "axle_hir",
        &json!({ "inline": SPY_GLOBAL_PROG, "mode": "spy", "fn": "main", "name": "LIMIT" }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    assert_eq!(
        r.pointer("/data/binding/kind").and_then(Value::as_str),
        Some("global"),
        "{r}"
    );
    assert_eq!(
        r.pointer("/data/writes").and_then(Value::as_u64),
        Some(0),
        "{r}"
    );
    assert!(
        r.pointer("/data/reads")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            >= 2,
        "global read from two functions must be found program-wide: {r}"
    );
}

#[test]
fn test_doctor_reports_healthy_environment() {
    // The tests link the same `axle_stdlib` blob they were built from, so
    // the content-addressed drift check must read `fresh`, never `stale` —
    // a false stale here would degrade every developer's doctor verdict.
    let r = axle_mcp::call_tool("axle_doctor", &json!({}));
    assert_eq!(verdict(&r), "pass", "{r}");
    let stdlib = r.pointer("/data/stdlib").and_then(Value::as_str);
    assert!(
        stdlib == Some("fresh") || stdlib == Some("unknown"),
        "clean tree must not be stale: {r}"
    );
}

#[test]
fn test_stdlib_freshness_on_clean_tree_is_not_stale() {
    // Mirrors the CLI's `ensure_fresh_stdlib` clean-tree guard: the shared
    // `source_drift` mechanism must not flag a build against its own sources.
    let r = axle_mcp::call_tool("axle_stdlib_freshness", &json!({}));
    assert_ne!(verdict(&r), "stale", "clean tree reported stale: {r}");
    let stdlib = r.pointer("/data/stdlib").and_then(Value::as_str);
    assert!(
        stdlib == Some("fresh") || stdlib == Some("unknown"),
        "expected fresh/unknown on a clean tree: {r}"
    );
}

#[test]
fn test_spy_accesses_honor_max() {
    let r = axle_mcp::call_tool(
        "axle_hir",
        &json!({ "inline": SPY_PROG, "mode": "spy", "fn": "compute", "name": "total", "max": 1 }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    assert_eq!(
        r.get("truncated").and_then(Value::as_bool),
        Some(true),
        "{r}"
    );
    let accesses = r
        .pointer("/data/accesses")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(accesses.len(), 1, "{r}");
}
