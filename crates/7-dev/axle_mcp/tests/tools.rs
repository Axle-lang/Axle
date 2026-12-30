//! End-to-end tests for the MCP tool surface, driven through the
//! in-process `call_tool` entry (the stdio transport is a thin wrapper
//! over it). Each tool covers a happy path and at least one failure.

use std::collections::HashSet;
use std::{env, fs};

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

/// `deep` lowers and verifies after sema; a program that lowers keeps the same verdict.
#[test]
fn test_check_deep_valid_program_passes() {
    let r = axle_mcp::call_tool("axle_check", &json!({ "inline": VALID, "deep": true }));
    assert_eq!(verdict(&r), "pass", "{r}");
}

/// A sema failure is reported by sema, in the same shape, whether or not `deep` is asked.
#[test]
fn test_check_deep_sema_failure_keeps_the_sema_diagnostics() {
    let plain = axle_mcp::call_tool("axle_check", &json!({ "inline": BAD }));
    let deep = axle_mcp::call_tool("axle_check", &json!({ "inline": BAD, "deep": true }));
    assert_eq!(verdict(&deep), "fail", "{deep}");
    assert_eq!(plain.get("diagnostics"), deep.get("diagnostics"));
}

/// A flag of the wrong type is refused: `"deep": "true"` read as `false` would
/// answer the cheap question while the caller believes the deep one was asked.
#[test]
fn test_check_deep_of_the_wrong_type_is_refused() {
    for deep in [json!("true"), json!(1), json!(null)] {
        let r = axle_mcp::call_tool("axle_check", &json!({ "inline": VALID, "deep": deep }));
        assert_eq!(verdict(&r), "fail", "{deep}: {r}");
        assert_eq!(r.pointer("/error/code"), Some(&json!("E_BAD_ARGS")), "{r}");
    }
}

/// The schema advertises the flag, so a client can ask for it.
#[test]
fn test_check_tool_schema_declares_deep() {
    let catalogue = axle_mcp::list_tools();
    let check = catalogue
        .as_array()
        .and_then(|tools| tools.iter().find(|t| t["name"] == "axle_check"))
        .expect("axle_check is listed");
    assert_eq!(
        check.pointer("/inputSchema/properties/deep/type"),
        Some(&json!("boolean"))
    );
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
    // The lowering stamps. A read codegen makes in place of a spelling test,
    // and the four that a hand-written list let fall out of this record once
    // already — one of them (`atomic_lowering`) after it had reached codegen.
    for key in ["link_symbol", "upsert_role", "intrinsic", "atomic_lowering"] {
        assert!(
            funcs[0].get(key).is_some(),
            "the lowering stamp `{key}` is missing from the record: {r}"
        );
    }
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

/// The client launches the release binary, so the rebuild the restart tool
/// tells an agent to run must build that one: a debug build refreshes a binary
/// nobody runs and the restarted server answers from the old compiler.
#[test]
fn test_restart_description_names_the_release_rebuild() {
    let tools = axle_mcp::list_tools();
    let description = tools
        .as_array()
        .into_iter()
        .flatten()
        .find(|t| t.get("name").and_then(Value::as_str) == Some("axle_restart"))
        .and_then(|t| t.get("description"))
        .and_then(Value::as_str)
        .unwrap_or("");
    assert!(
        description.contains("`cargo build --release -p axle_mcp`"),
        "the restart tool must tell the agent to rebuild the release binary: {description}"
    );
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
fn test_sandbox_write_dot_and_device_names_rejected_as_bad_args() {
    for name in [".", "NUL", "con.axle", "Com1"] {
        let r = axle_mcp::call_tool(
            "sandbox_write",
            &json!({ "session": "mcp-test-names", "name": name, "source": "" }),
        );
        assert_eq!(verdict(&r), "fail", "{name}: {r}");
        assert_eq!(
            r.pointer("/error/code").and_then(Value::as_str),
            Some("E_BAD_ARGS"),
            "{name}: {r}"
        );
    }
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
    var total : i32 = n;
    total = total + base;
    return total + base;
}

fn main() : i32 {
    var p : Point = Point { x: 1, y: 2 };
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
    var total : i32 = n;
    total = total + base;
    return total + base;
}

fn main() : i32 {
    return compute(5);
}
"#;

/// A global read from two functions — proves the global spy scans the whole
/// program, not just the named function. An integer `const`, the kind
/// `const_fold` substitutes at every read: the spy reads the program before
/// that rewrite, so the sites are still there.
const SPY_GLOBAL_PROG: &str = r#"
const LIMIT : i32 = 100;

fn other() : i32 {
    return LIMIT + 1;
}

fn main() : i32 {
    if (LIMIT > 50) {
        return 0;
    }
    return 1;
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

/// `why:` is the mode that answers what sema *decided*, not what the code says.
/// An indexed read must state its bounds-check verdict and where its element
/// count comes from — facts the plain `fn:` slice does not carry, which is the
/// whole reason the mode exists.
#[test]
fn test_hir_why_mode_annotates_the_decisions() {
    const SRC: &str =
        "fn peek(a : i64[], i : i32) : i64 { return a[i]; }\nfn main() : i32 { return 0; }";
    let why = axle_mcp::call_tool("axle_hir", &json!({ "inline": SRC, "mode": "why:peek" }));
    assert_eq!(verdict(&why), "pass", "{why}");
    let text = why
        .pointer("/data/hir")
        .and_then(Value::as_str)
        .unwrap_or("");
    assert!(text.contains("// check="), "no bounds verdict in:\n{text}");
    assert!(text.contains("// len="), "no length source in:\n{text}");

    // The discriminating half: the plain slice of the same function says none
    // of it, so the assertions above cannot be passing on the code alone.
    let plain = axle_mcp::call_tool("axle_hir", &json!({ "inline": SRC, "mode": "fn:peek" }));
    let plain_text = plain
        .pointer("/data/hir")
        .and_then(Value::as_str)
        .unwrap_or("");
    assert!(
        !plain_text.contains("// check="),
        "the plain slice must stay decision-free:\n{plain_text}"
    );
}

/// The mode that did not exist: a refusal that names the missing premise.
///
/// `a / b` cannot be strength-reduced because `b` is not a literal. Before the
/// journal that left nothing behind but the absence of the node from a set —
/// the answer was "read div_guard's source". Now it is a query, and it says
/// what would unblock it.
#[test]
fn test_why_not_names_the_missing_premise_and_the_fix() {
    const SRC: &str =
        "fn q(a : i64, b : i64) : i64 { return a / b; }\nfn main() : i32 { return 0; }";
    let r = axle_mcp::call_tool("axle_why", &json!({ "inline": SRC, "target": "not:div" }));
    assert_eq!(verdict(&r), "pass", "{r}");
    let first = r.pointer("/data/declined/0").cloned().unwrap_or_default();
    assert_eq!(
        first.pointer("/outcome").and_then(Value::as_str),
        Some("declined")
    );
    assert_eq!(
        first.pointer("/why").and_then(Value::as_str),
        Some("DivisorNotLiteral"),
        "the refusal must name the premise, not the symptom: {r}"
    );
    assert!(
        first
            .pointer("/unblocked_by")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty()),
        "a refusal must say what would supply the premise: {r}"
    );
}

/// A pass that abandons a whole loop must say so.
///
/// `loop_bounds_hoist` files a verdict per access, from the walk that rewrites
/// the guards — which only runs on a loop that passed every gate. A loop
/// rejected *at* a gate therefore recorded nothing, and the pass was absent
/// from the journal exactly where it was the one that decided: the reader saw
/// `range` and `bounds_dom` decline, which they also do when the hoist
/// succeeds, and had no way to tell the two apart.
///
/// Here the body calls a callee too large to inline, so the array could be
/// reallocated under a single preheader precheck and every `a[i]` keeps its
/// guard. The refusal must name that call.
#[test]
fn test_why_not_names_the_loop_the_hoist_abandoned() {
    // `scale` carries a loop, so `inline_trivial` leaves the call standing.
    const CALL_IN_BODY: &str = "fn scale(v : i32, f : i32) : i32 {\n\
                                \x20   var acc : i32 = 0;\n\
                                \x20   for (var k : i32 = 0; k < f; k = k + 1) { acc = acc + v; }\n\
                                \x20   return acc;\n\
                                }\n\
                                fn main() : i32 {\n\
                                \x20   var a : i32[] = [0, 0, 0, 0];\n\
                                \x20   let f : i32 = 2;\n\
                                \x20   for (i of 0..4) { a[i] = scale(3, f); }\n\
                                \x20   return a[3];\n\
                                }\n";
    let r = axle_mcp::call_tool(
        "axle_why",
        &json!({ "inline": CALL_IN_BODY, "target": "not:bounds" }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    let rows = r
        .pointer("/data/declined")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let hoist = rows
        .iter()
        .find(|d| d.pointer("/pass").and_then(Value::as_str) == Some("loop_bounds_hoist"))
        .unwrap_or_else(|| {
            panic!("the pass that abandoned the loop filed no refusal: {r}");
        });
    assert_eq!(
        hoist.pointer("/why").and_then(Value::as_str),
        Some("LoopContainsCall"),
        "the refusal must name the premise: {hoist}"
    );
    assert!(
        hoist
            .pointer("/detail")
            .and_then(Value::as_str)
            .is_some_and(|d| d.contains("call")),
        "the detail must name the body shape that has to go: {hoist}"
    );

    // The discriminating half: a call-free loop over the same range hoists, so
    // the refusal above is this pass's verdict on this loop and not a row it
    // files everywhere. The buffer's length is a run-time value: a literal's
    // length is proven at every access and leaves the hoist nothing to do.
    const NO_CALL_IN_BODY: &str = "use std::sys::process::argc;\n\
                                   fn main() : i32 {\n\
                                   \x20   let n : i64 = (argc() as i64) + 4;\n\
                                   \x20   var a : i32[] = new i32[n];\n\
                                   \x20   var s : i32 = 0;\n\
                                   \x20   for (i of 0..4) { a[i] = 3; s = s + a[i]; }\n\
                                   \x20   return s;\n\
                                   }\n";
    let ok = axle_mcp::call_tool(
        "axle_why",
        &json!({ "inline": NO_CALL_IN_BODY, "target": "fn:main" }),
    );
    assert_eq!(verdict(&ok), "pass", "{ok}");
    let applied = ok
        .pointer("/data/decisions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .any(|d| {
            d.pointer("/pass").and_then(Value::as_str) == Some("loop_bounds_hoist")
                && d.pointer("/outcome").and_then(Value::as_str) == Some("applied")
        });
    assert!(applied, "the call-free loop must hoist: {ok}");
}

/// A refusal set of any size is first read as a distribution: which premise is
/// missing most often decides where the work goes. The per-site list is capped
/// by the budget, so a distribution counted off *it* reports the cap's shape —
/// which is why the histogram is folded over every hit and asserted here with
/// the cap set to one.
#[test]
fn test_why_not_groups_every_refusal_by_blocker_past_the_display_cap() {
    const SRC: &str = "fn pick(a : i32[], i : i64, j : i64) : i32 \
                       ! IndexOutOfBoundsException {\n\
                       \x20   return a[i] + a[j];\n\
                       }\n\
                       fn main() : i32 ! IndexOutOfBoundsException {\n\
                       \x20   var a : i32[] = [1, 2, 3, 4];\n\
                       \x20   return pick(a, 0, 1);\n\
                       }\n";
    let r = axle_mcp::call_tool(
        "axle_why",
        &json!({ "inline": SRC, "target": "not:bounds", "max": 1 }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");

    let shown = r
        .pointer("/data/declined")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let total = r
        .pointer("/data/total")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    assert_eq!(
        shown, 1,
        "the cap must actually bite for this to prove anything"
    );
    assert!(
        total > 1,
        "the fixture must refuse more than it prints: {r}"
    );

    let rows = r
        .pointer("/data/by_blocker")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(!rows.is_empty(), "a refusal set must be grouped: {r}");
    let counted: u64 = rows
        .iter()
        .map(|row| row.pointer("/count").and_then(Value::as_u64).unwrap_or(0))
        .sum();
    assert_eq!(
        counted, total,
        "the histogram must cover every refusal, not the printed prefix: {r}"
    );
    for row in &rows {
        assert!(
            row.pointer("/blocker")
                .and_then(Value::as_str)
                .is_some_and(|b| !b.is_empty()),
            "each row names its premise: {row}"
        );
        assert!(
            row.pointer("/unblocked_by")
                .and_then(Value::as_str)
                .is_some_and(|u| !u.is_empty()),
            "each row says what would supply it: {row}"
        );
    }

    // A refusal is filed per pass per obligation, and several passes ask about
    // the same access — so the site count is what a reader wanting "how many
    // guarded accesses" needs, and it must not be read off the refusal count.
    let sites = r
        .pointer("/data/distinct_sites")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    assert!(sites >= 1, "the refusals stand on real nodes: {r}");
    assert!(
        sites <= total,
        "sites cannot outnumber the refusals that name them: {r}"
    );
}

/// The discriminating half: the same shape with a literal divisor is *applied*,
/// so `not:` is reporting a real verdict rather than everything it sees.
#[test]
fn test_why_summary_counts_both_outcomes() {
    const SRC: &str =
        "fn q(a : i64, b : i64) : i64 { return (a / 2) + (a / b); }\nfn main() : i32 { return 0; }";
    let r = axle_mcp::call_tool("axle_why", &json!({ "inline": SRC, "target": "summary" }));
    assert_eq!(verdict(&r), "pass", "{r}");
    let rows = r
        .pointer("/data/by_subject")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let div = rows
        .iter()
        .find(|row| row.pointer("/subject").and_then(Value::as_str) == Some("div guard"))
        .cloned()
        .expect("the div guard subject is reported");
    assert!(
        div.pointer("/applied").and_then(Value::as_u64).unwrap_or(0) >= 1,
        "{r}"
    );
    assert!(
        div.pointer("/declined")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            >= 1,
        "{r}"
    );
}

/// The grid, and the discipline that makes it readable: a cell equal to the
/// baseline reports an empty delta, a cell that differs names only the fields
/// that moved.
///
/// `-O3` against `-O0` is the axis whose effect is beyond doubt; the transform
/// axis is guarded where it lives, in `axle_sema`'s `TransformsToggle`.
#[test]
fn test_matrix_reports_only_what_differs() {
    const SRC: &str = "fn q(n : i64) : i64 {\n\
                       \x20   var acc : i64 = 0;\n\
                       \x20   var i : i64 = 0;\n\
                       \x20   while (i < n) { acc = acc + (n * 4); i = i + 1; }\n\
                       \x20   return acc;\n\
                       }\n\
                       fn main() : i32 { return q(4) as i32; }";
    let r = axle_mcp::call_tool(
        "axle_matrix",
        &json!({
            "sources": [{ "label": "loop", "inline": SRC }],
            "configs": [{ "label": "O0", "opt": 0 }, { "label": "O3", "opt": 3 }],
        }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    let cells = r
        .pointer("/data/cells")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(cells.len(), 2, "one source x two configs: {r}");
    assert!(
        cells[0]
            .pointer("/delta")
            .and_then(Value::as_array)
            .is_some_and(|d| d.is_empty()),
        "the baseline cell must differ from itself in nothing: {r}"
    );
    assert!(
        cells[1]
            .pointer("/delta")
            .and_then(Value::as_array)
            .is_some_and(|d| !d.is_empty()),
        "-O3 must differ from -O0 somewhere: {r}"
    );
}

/// A misspelled transform is rejected, not ignored. A run that silently kept
/// the full pipeline would report "this pass changes nothing" — a wrong answer
/// shaped exactly like a real one.
#[test]
fn test_matrix_rejects_an_unknown_transform() {
    let r = axle_mcp::call_tool(
        "axle_matrix",
        &json!({
            "sources": [{ "inline": "fn main() : i32 { return 0; }" }],
            "configs": [{ "without": ["licmm"] }],
        }),
    );
    assert_eq!(verdict(&r), "fail", "{r}");
    assert_eq!(
        r.pointer("/error/class").and_then(Value::as_str),
        Some("TOOL")
    );
}

/// The journal spans passes, not one. A single program should surface the
/// verdicts of several — that breadth is what makes `summary` a map of where
/// to look rather than a report on one analysis.
#[test]
fn test_why_summary_spans_several_passes() {
    const SRC: &str = "fn q(a : i64, b : i64) : i64 {\n\
                       \x20   let xs : i64[] = new i64[8];\n\
                       \x20   return (a / b) + xs[0];\n\
                       }\n\
                       fn main() : i32 { return 0; }";
    let r = axle_mcp::call_tool("axle_why", &json!({ "inline": SRC, "target": "summary" }));
    assert_eq!(verdict(&r), "pass", "{r}");
    let rows = r
        .pointer("/data/by_subject")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let passes: HashSet<&str> = rows
        .iter()
        .filter_map(|row| row.pointer("/pass").and_then(Value::as_str))
        .collect();
    assert!(
        passes.len() >= 2,
        "one program should surface more than one pass's verdicts, got {passes:?}: {r}"
    );
}

/// The join that had never been made: the profiler knows which passes ran, the
/// journal knows what they concluded, and neither alone answers "where in the
/// pipeline did my program stop being optimised".
#[test]
fn test_trace_joins_the_pass_order_with_its_verdicts() {
    const SRC: &str =
        "fn q(a : i64, b : i64) : i64 { return a / b; }\nfn main() : i32 { return 0; }";
    let r = axle_mcp::call_tool("axle_trace", &json!({ "inline": SRC }));
    assert_eq!(verdict(&r), "pass", "{r}");
    let rows = r
        .pointer("/data/pipeline")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        rows.len() > 10,
        "the analyses schedule alone is dozens of passes: {r}"
    );

    // Ordered: the sequence is the pipeline, not a set.
    let seqs: Vec<u64> = rows
        .iter()
        .filter_map(|x| x.pointer("/seq").and_then(Value::as_u64))
        .collect();
    assert!(
        seqs.windows(2).all(|w| w[0] < w[1]),
        "rows must be in pass order: {r}"
    );

    // And joined: `div_guard` ran AND refused, which is the whole point —
    // either half alone would leave the reader guessing.
    let div = rows
        .iter()
        .find(|x| x.pointer("/pass").and_then(Value::as_str) == Some("div_guard"))
        .cloned()
        .expect("div_guard is in the schedule");
    assert!(
        div.pointer("/declined")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            >= 1,
        "the pass ran and its refusal must show on its own row: {r}"
    );
}

/// Coverage is total for "did this pass do anything", and deep only where a
/// pass was instrumented. Both tiers must show, or the answer is misleading: a
/// reader would take silence for "this pass is irrelevant".
///
/// The rows that legitimately carry no verdict are the lowering *phases*
/// (`lower`, `freeze`, …) — they are timed like passes but decide
/// nothing, so the assertions below name scheduled passes rather than
/// demanding every row speak.
#[test]
fn test_trace_covers_every_pass_not_only_the_instrumented_ones() {
    const SRC: &str =
        "fn q(a : i64, b : i64) : i64 { return a / b; }\nfn main() : i32 { return 0; }";
    let r = axle_mcp::call_tool("axle_trace", &json!({ "inline": SRC, "max": 2000 }));
    assert_eq!(verdict(&r), "pass", "{r}");
    let rows = r
        .pointer("/data/pipeline")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let row = |name: &str| -> Value {
        rows.iter()
            .find(|x| x.pointer("/pass").and_then(Value::as_str) == Some(name))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let effect = |name: &str| -> String {
        row(name)
            .pointer("/effect")
            .and_then(Value::as_str)
            .unwrap_or("not observed")
            .to_string()
    };
    let sites = |name: &str| -> u64 {
        let x = row(name);
        x.pointer("/applied").and_then(Value::as_u64).unwrap_or(0)
            + x.pointer("/declined").and_then(Value::as_u64).unwrap_or(0)
    };

    // The claim: a pass nobody instrumented still reports whether it did
    // anything. Three of them, from both schedules, so this cannot pass on one
    // lucky row. The observer's answer is the `effect` field — it is a
    // statement about the pass, not a per-site verdict, and counting it as one
    // would give every scheduled pass a decision it never took.
    for pass in ["subclass_closure", "rtti_layout", "slot_class"] {
        assert_ne!(
            effect(pass),
            "not observed",
            "`{pass}` has no hook of its own and must still report from the \
             schedule-level observer: {r}"
        );
        assert_eq!(
            sites(pass),
            0,
            "`{pass}` is uninstrumented, so it must contribute no per-site \
             verdicts — the observer's row is not one: {r}"
        );
    }

    // And an instrumented pass reports its own verdicts on top of the
    // observer's: the deep tier is additive, not a replacement.
    assert_ne!(effect("div_guard"), "not observed", "{r}");
    assert!(
        sites("div_guard") >= 1,
        "an instrumented pass reports per-site verdicts of its own: {r}"
    );
}

// ---------------------------------------------------------------------------
// The two questions the introspection surface exists to answer, as fixtures.
// ---------------------------------------------------------------------------

/// The same access, elidable and not, one character apart. `i >= 1` proves the
/// lower half of `a[i - 1]`; `i >= 0` does not. `now()` is a native call, so
/// the index is opaque to the LLVM pipeline and the difference cannot be
/// recovered downstream — which is what makes the pair a measurement of the
/// sema proof rather than of LLVM's constant folding.
const ELIDE_PAIR: &str = r#"
use std::sys::now;

fn down(a : i32[], i : i64) : i32 ! IndexOutOfBoundsException {
    if (i >= LOWER && i < a.length) {
        return a[i - 1];
    }
    return -1;
}

fn main() : i32 ! IndexOutOfBoundsException {
    var a : i32[] = [10, 20, 30, 40];
    var i : i64 = (now() % 3) + 1;
    return down(a, i);
}
"#;

fn elidable() -> String {
    ELIDE_PAIR.replace("LOWER", "1")
}

fn not_elidable() -> String {
    ELIDE_PAIR.replace("LOWER", "0")
}

fn cell<'a>(r: &'a Value, source: &str, config: &str) -> &'a Value {
    r.pointer("/data/cells")
        .and_then(Value::as_array)
        .and_then(|cells| {
            cells.iter().find(|c| {
                c.get("source").and_then(Value::as_str) == Some(source)
                    && c.get("config").and_then(Value::as_str) == Some(config)
            })
        })
        .unwrap_or_else(|| panic!("no cell {source}/{config} in {r}"))
}

fn count(c: &Value, name: &str) -> u64 {
    c.pointer(&format!("/counts/{name}"))
        .and_then(Value::as_u64)
        .unwrap_or_else(|| panic!("no count `{name}` in {c}"))
}

#[test]
fn test_matrix_hir_stage_separates_an_elided_index_from_a_kept_one() {
    let r = axle_mcp::call_tool(
        "axle_matrix",
        &json!({
            "stage": "hir",
            "sources": [
                { "label": "elidable", "inline": elidable() },
                { "label": "kept", "inline": not_elidable() },
            ],
            "configs": [{ "label": "O0" }],
        }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    let e = cell(&r, "elidable", "O0");
    let k = cell(&r, "kept", "O0");
    assert_eq!(count(e, "elided_indices"), 1, "the proof should fire: {e}");
    assert_eq!(count(e, "checked_indices"), 0, "{e}");
    assert_eq!(count(k, "elided_indices"), 0, "one character apart: {k}");
    assert_eq!(count(k, "checked_indices"), 1, "{k}");
}

#[test]
fn test_matrix_llvm_stage_keeps_the_difference_through_o3() {
    // The bounds trap the sema proof removed must still be absent after the
    // whole LLVM pipeline has run. Without an opaque index this assertion
    // would hold vacuously — both variants fold to the same thing — so the
    // kept side asserts the traps are actually there at O3 too.
    let r = axle_mcp::call_tool(
        "axle_matrix",
        &json!({
            "stage": "llvm",
            "sources": [
                { "label": "elidable", "inline": elidable() },
                { "label": "kept", "inline": not_elidable() },
            ],
            "configs": [{ "label": "O0", "opt": 0 }, { "label": "O3", "opt": 3 }],
        }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    for cfg in ["O0", "O3"] {
        assert_eq!(
            count(cell(&r, "elidable", cfg), "bounds_traps"),
            0,
            "the proven access must carry no trap at {cfg}: {r}"
        );
        assert!(
            count(cell(&r, "kept", cfg), "bounds_traps") > 0,
            "the unproven access must keep its trap at {cfg} — if this is 0, \
             the index was not opaque and the pair measures nothing: {r}"
        );
    }
}

#[test]
fn test_matrix_llvm_stage_counts_an_event_at_its_call_site_not_its_declaration() {
    // Every runtime symbol the module might branch to is declared at column
    // zero, and the declaration survives the removal of the last call site.
    // The loop below indexes a four-slot array over `0..4`: the proof holds,
    // no `axle_panic_oob` call is emitted, and the module still declares one.
    // A count taken over the whole text reports `bounds_traps: 1` there — a
    // floor the metric can never go below, which reads as "one trap left"
    // exactly where the answer is none. `allocations` is asserted alongside it
    // because it is the same reading on a symbol that IS called once: the
    // array's `@malloc`, plus its declaration, reported two.
    //
    // The level is `-O1`, and that is load-bearing: bounds elision is an
    // `Optimise`-tier analysis, so `-O0` skips it and the index keeps its
    // runtime guard — a real call, which the counter reports as one. `-O0` is
    // the floor that exists to answer "is one of my optimisations doing this",
    // so the level a measurement like this one is taken at decides what it
    // measures.
    const ONE_ALLOC_NO_TRAP: &str = "fn main() : i32 {\n\
                                     \x20   var a : i32[] = [1, 2, 3, 4];\n\
                                     \x20   var s : i32 = 0;\n\
                                     \x20   for (i of 0..4) { s = s + a[i]; }\n\
                                     \x20   return s;\n\
                                     }\n";
    let r = axle_mcp::call_tool(
        "axle_matrix",
        &json!({
            "stage": "llvm",
            "sources": [{ "label": "proven", "inline": ONE_ALLOC_NO_TRAP }],
            "configs": [{ "label": "O1", "opt": 1 }],
        }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    let c = cell(&r, "proven", "O1");
    assert_eq!(
        count(c, "bounds_traps"),
        0,
        "the module declares the trap and never calls it: {c}"
    );
    assert_eq!(
        count(c, "allocations"),
        1,
        "one array, one malloc — the declaration is not a second one: {c}"
    );
}

#[test]
fn test_matrix_hir_stage_sees_a_transform_the_llvm_stage_cannot() {
    // Turning a sema fold off and reading only the IR says "no difference",
    // because the LLVM pipeline folds the same expression itself. That is the
    // reading that makes a working toggle look broken, so both stages are
    // asserted here together: HIR moves, LLVM does not.
    const FOLDABLE: &str = "fn main() : i32 {\n\
                            \x20   var a : i64 = 2 + 3 * 4;\n\
                            \x20   return a as i32;\n\
                            }\n";
    let grid = |stage: &str| {
        axle_mcp::call_tool(
            "axle_matrix",
            &json!({
                "stage": stage,
                "sources": [{ "label": "s", "inline": FOLDABLE }],
                "configs": [
                    { "label": "on" },
                    { "label": "off", "without": ["const_fold"] },
                ],
            }),
        )
    };
    let hir = grid("hir");
    assert!(
        count(cell(&hir, "s", "off"), "arithmetic") > count(cell(&hir, "s", "on"), "arithmetic"),
        "const_fold off must leave the arithmetic unfolded in the HIR: {hir}"
    );
    let llvm = grid("llvm");
    assert_eq!(
        count(cell(&llvm, "s", "off"), "instructions"),
        count(cell(&llvm, "s", "on"), "instructions"),
        "the LLVM pipeline folds it either way — if this ever differs, the \
         claim in this test's comment has changed: {llvm}"
    );
}

#[test]
fn test_matrix_all_cells_failing_reports_the_cell_diagnostic() {
    let r = axle_mcp::call_tool(
        "axle_matrix",
        &json!({
            "sources": [{ "label": "bad", "inline": BAD }],
            "configs": [{ "label": "O0" }],
        }),
    );
    assert_eq!(verdict(&r), "fail", "{r}");
    let summary = r.get("summary").and_then(Value::as_str).unwrap_or("");
    assert!(
        summary.contains("bad/O0") && summary.contains('E'),
        "the grid must name the failing cell and carry its diagnostic, \
         not just say nothing compiled: {summary}"
    );
}

#[test]
fn test_why_fn_reports_the_bounds_refusal_taken_inside_that_function() {
    // A per-site verdict recorded with no node is unreachable from `fn:`,
    // which is the query a reader actually types. `down` is where the kept
    // check lives, so the refusal must surface there.
    let r = axle_mcp::call_tool(
        "axle_why",
        &json!({ "inline": not_elidable(), "target": "fn:down", "max": 40 }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    let decisions = r
        .pointer("/data/decisions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let bounds: Vec<&Value> = decisions
        .iter()
        .filter(|d| d.get("subject").and_then(Value::as_str) == Some("bounds check"))
        .collect();
    assert!(
        !bounds.is_empty(),
        "`fn:down` must report the bounds verdicts taken inside it: {r}"
    );
    assert!(
        bounds.iter().any(|d| {
            d.get("outcome").and_then(Value::as_str) == Some("declined")
                && d.get("unblocked_by").and_then(Value::as_str).is_some()
        }),
        "a refusal must name what would unblock it: {r}"
    );
}

#[test]
fn test_why_not_names_the_missing_premise_of_the_kept_check() {
    let r = axle_mcp::call_tool(
        "axle_why",
        &json!({ "inline": not_elidable(), "target": "not:bounds", "max": 40 }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    let declined = r
        .pointer("/data/declined")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        declined
            .iter()
            .any(|d| { d.get("why").and_then(Value::as_str) == Some("IndexNotProvenNonNegative") }),
        "the half of the proof that is missing is the lower one, and the \
         refusal must say so rather than restating that the check is there: {r}"
    );
}

#[test]
fn test_why_fn_reports_a_whole_function_verdict_with_no_site() {
    // `inline_decision` records against the function, not a node. Scoping
    // `fn:` on nodes alone drops it, so "why was this not inlined" came back
    // empty for the very function the verdict was filed against.
    let r = axle_mcp::call_tool(
        "axle_why",
        &json!({ "inline": elidable(), "target": "fn:down", "max": 60 }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    let decisions = r
        .pointer("/data/decisions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        decisions
            .iter()
            .any(|d| d.get("pass").and_then(Value::as_str) == Some("inline_decision")),
        "the inline verdict for `down` must be reachable from `fn:down`: {r}"
    );
}

#[test]
fn test_matrix_unknown_stage_is_refused() {
    let r = axle_mcp::call_tool(
        "axle_matrix",
        &json!({
            "stage": "assembly",
            "sources": [{ "label": "s", "inline": VALID }],
        }),
    );
    assert_eq!(verdict(&r), "fail", "{r}");
    assert_eq!(
        r.pointer("/error/class").and_then(Value::as_str),
        Some("TOOL"),
        "an unknown stage is the caller's mistake, not the code's: {r}"
    );
}

/// The observer reaches an analysis nobody instrumented and reports that it
/// changed the program — end to end, through the real schedule.
///
/// It does **not** isolate the fingerprint's field coverage: `relational` also
/// rewrites shapes, so this still passes if the fingerprint stops hashing stamp
/// *values*. That property is pinned where it can be isolated, on a program
/// with one stamp flipped and nothing else
/// (`axle_hir::integrity`'s tests).
#[test]
fn test_pass_effect_reports_an_uninstrumented_analysis_as_having_changed_something() {
    let r = axle_mcp::call_tool(
        "axle_trace",
        &json!({ "inline": elidable(), "filter": "relational", "max": 100 }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    let rows = r
        .pointer("/data/pipeline")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let effects: Vec<&str> = rows
        .iter()
        .filter_map(|x| x.pointer("/effect").and_then(Value::as_str))
        .collect();
    assert!(
        effects.contains(&"changed something"),
        "`relational` changes this sample and carries no hook of its own, so \
         the schedule-level observer is the only thing that can say so: {r}"
    );
}

/// Every recorded pass name must be a row the schedule actually ran.
///
/// `Decision::pass` is a `&'static str` on purpose — the schedule table is the
/// single source of those names, and a parallel enum would be a second one to
/// drift against. What a string cannot do is fail to compile when misspelled,
/// so the join is asserted instead: a verdict whose pass matches no pipeline
/// row is unreachable from `axle_trace` and invisible in every per-pass report,
/// silently, because an empty answer is a legitimate answer everywhere else.
#[test]
fn test_every_recorded_pass_name_matches_a_scheduled_pass() {
    let src = elidable();
    let trace = axle_mcp::call_tool("axle_trace", &json!({ "inline": src, "max": 2000 }));
    let scheduled: Vec<String> = trace
        .pointer("/data/pipeline")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|r| r.pointer("/pass").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    assert!(
        !scheduled.is_empty(),
        "the pipeline must not be empty: {trace}"
    );

    // Every per-site verdict in the journal, by the pass that filed it.
    let why = axle_mcp::call_tool(
        "axle_why",
        &json!({ "inline": src, "target": "summary", "max": 500 }),
    );
    let recorded: Vec<String> = why
        .pointer("/data/by_subject")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|r| r.pointer("/pass").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    assert!(
        !recorded.is_empty(),
        "the deep tier must have recorded something: {why}"
    );

    for pass in &recorded {
        assert!(
            scheduled.contains(pass),
            "`{pass}` filed a verdict but is not a scheduled pass — the name \
             does not join, so the verdict is invisible: {scheduled:?}"
        );
    }
}

/// A heap allocation that never leaves its frame, beside one that is returned.
/// The pass decides both, and until it recorded them the difference between a
/// stack value and a heap value was invisible in every report.
const ESCAPE_PAIR: &str = r#"
class Point {
    pub(file) x : i64;
    pub(file) y : i64;
}

fn confined() : i64 {
    var p : Point = new Point();
    p.x = 3;
    p.y = 4;
    return p.x + p.y;
}

fn escaping() : Point {
    var q : Point = new Point();
    q.x = 1;
    return q;
}

fn main() : i32 {
    let r : Point = escaping();
    return (confined() + r.x) as i32;
}
"#;

#[test]
fn test_why_reports_both_sides_of_the_stack_promotion() {
    let r = axle_mcp::call_tool(
        "axle_why",
        &json!({ "inline": ESCAPE_PAIR, "target": "summary", "max": 200 }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    let row = r
        .pointer("/data/by_subject")
        .and_then(Value::as_array)
        .and_then(|rows| {
            rows.iter().find(|x| {
                x.pointer("/pass").and_then(Value::as_str) == Some("escape_promote")
                    && x.pointer("/subject").and_then(Value::as_str) == Some("allocation tier")
            })
        })
        .cloned()
        .unwrap_or_else(|| panic!("escape_promote filed no allocation verdict: {r}"));

    // Both halves, because either alone is the answer to a different question:
    // "why is this on the heap" needs the refusal, "did my value stay on the
    // stack" needs the application.
    assert!(
        row.pointer("/applied").and_then(Value::as_u64).unwrap_or(0) >= 1,
        "the confined allocation must be reported as promoted: {row}"
    );
    assert!(
        row.pointer("/declined")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            >= 1,
        "the returned allocation must be reported as refused: {row}"
    );
}

#[test]
fn test_why_not_names_the_escape_as_the_reason_for_the_heap() {
    let r = axle_mcp::call_tool(
        "axle_why",
        &json!({ "inline": ESCAPE_PAIR, "target": "not:allocation", "max": 50 }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    let declined = r
        .pointer("/data/declined")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        declined
            .iter()
            .any(|d| d.get("why").and_then(Value::as_str) == Some("EscapesFrame")),
        "a value returned from its frame must be reported as escaping, not \
         merely as `heap`: {r}"
    );
}

#[test]
fn test_why_reports_the_value_range_engine_separately_from_the_relational_one() {
    // Both decide bounds checks and they disagree on this sample — the
    // interval engine cannot prove `i - 1 >= 0` from `i >= 1` and the
    // difference-bound engine can. A report that named only "bounds check"
    // without the pass would show one verdict contradicting the other.
    let r = axle_mcp::call_tool(
        "axle_why",
        &json!({ "inline": elidable(), "target": "summary", "max": 200 }),
    );
    let passes: Vec<&str> = r
        .pointer("/data/by_subject")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter(|x| x.pointer("/subject").and_then(Value::as_str) == Some("bounds check"))
                .filter_map(|x| x.pointer("/pass").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    assert!(
        passes.contains(&"range"),
        "the interval engine must report: {r}"
    );
    assert!(
        passes.contains(&"relational"),
        "the difference-bound engine must report: {r}"
    );
}

/// Every tool advertises `inline`, `file` and `project` through `input_props`,
/// so honouring only one of them is a contract stated and not kept: the caller
/// gets a compile of the empty string and a diagnostic about the wrong thing.
#[test]
fn test_trace_accepts_a_file_input_like_every_other_tool() {
    let dir = env::temp_dir().join(format!("axle_mcp_trace_input_{}", std::process::id()));
    let _ = fs::create_dir_all(&dir);
    let path = dir.join("traced.axle");
    fs::write(&path, elidable()).expect("fixture written");

    let r = axle_mcp::call_tool(
        "axle_trace",
        &json!({ "file": path.to_string_lossy(), "max": 2000 }),
    );
    assert_eq!(verdict(&r), "pass", "a file input must compile: {r}");
    let rows = r
        .pointer("/data/pipeline")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        rows.len() > 20,
        "the pipeline must be the real one, not a compile of nothing: {r}"
    );
    let _ = fs::remove_file(&path);
}

// ---------------------------------------------------------------------------
// A decision taken above the function bodies still reaches the observer.
// ---------------------------------------------------------------------------

/// The `effect` the schedule-level observer filed for one pass.
fn trace_effect(trace: &Value, pass: &str) -> String {
    trace
        .pointer("/data/pipeline")
        .and_then(Value::as_array)
        .and_then(|rows| {
            rows.iter()
                .find(|r| r.pointer("/pass").and_then(Value::as_str) == Some(pass))
        })
        .and_then(|r| r.pointer("/effect"))
        .and_then(Value::as_str)
        .unwrap_or("absent")
        .to_string()
}

/// Destructor synthesis is a row no toggle reaches, and it must be observed
/// like any other. Reaching the journal as a timing row carrying no verdict —
/// printed as *not observed*, the reading reserved for a lowering phase —
/// would send a reader asking who frees their class's array to look somewhere
/// else entirely.
///
/// What it writes is a program-level table and a function appended to the
/// program, neither of which a walk over the original bodies can see: the pass
/// that removes a leak reads as inert unless the fingerprint reaches both.
///
/// The control declares no class of its own, yet the standard library's
/// exception classes own a message and take a synthesised destructor in every
/// program, so the pass cannot read as inert there: the control asserts only
/// that a verdict is filed, which is what `not observed` would fail.
#[test]
fn test_trace_row_without_toggle_is_observed() {
    const OWNS_HEAP: &str = "class Bag { pub(file) items : i64[]; \
                             Bag() { self.items = new i64[4]; } }\n\
                             fn main() : i32 { var b : Bag = new Bag(); \
                             return b.items.length as i32; }";
    const NOTHING_TO_FREE: &str = "fn main() : i32 { return 0; }";

    let synthesised = axle_mcp::call_tool("axle_trace", &json!({ "inline": OWNS_HEAP }));
    assert_eq!(verdict(&synthesised), "pass", "{synthesised}");
    assert_eq!(
        trace_effect(&synthesised, "synth_destructors"),
        "changed something",
        "a row no toggle reaches must still report its effect: {synthesised}"
    );

    let untouched = axle_mcp::call_tool("axle_trace", &json!({ "inline": NOTHING_TO_FREE }));
    assert_eq!(verdict(&untouched), "pass", "{untouched}");
    let untouched_effect = trace_effect(&untouched, "synth_destructors");
    assert!(
        matches!(
            untouched_effect.as_str(),
            "changed something" | "ran, changed nothing"
        ),
        "the pass must report a verdict whether or not this program owns heap, never \
         the reading reserved for a lowering phase: {untouched}"
    );
}

/// A verdict is placed by the HIR node it names, so a pass that files an index
/// of its own — a CFG node, a sequence number — under that name answers a
/// different question in the same words. `relational` did: it filed the CFG
/// position of the access, which collides with whatever expression happens to
/// carry the same number, so its refusal was reported inside the wrong function
/// or, as here, inside none at all.
///
/// The discriminating half is that the *other* two bounds passes agree: `range`
/// and `bounds_dom` anchor at the receiver and were always reachable from
/// `fn:`. Asserting only that some bounds verdict shows up would pass on their
/// rows alone, which is exactly how this survived.
///
/// Only decisions that name a node are compared: the pass also files a verdict
/// about a whole function (whether its entry fact may be concluded from its call
/// sites), which belongs to every function and is anchored on none of its accesses.
#[test]
fn test_why_fn_reports_the_relational_verdict_at_the_access_it_is_about() {
    const TWO_FNS: &str = "fn first(a : i64, b : i64) : i64 { return a + b; }\n\
                           fn second(xs : i64[], n : i64) : i64 {\n\
                           \x20   var t : i64 = 0;\n\
                           \x20   var i : i64 = 0;\n\
                           \x20   while (i < n) { t = t + xs[i]; i = i + 1; }\n\
                           \x20   return t;\n\
                           }\n\
                           fn main() : i32 { return 0; }";

    let passes = |target: &str| -> Vec<String> {
        let r = axle_mcp::call_tool(
            "axle_why",
            &json!({ "inline": TWO_FNS, "target": target, "max": 400 }),
        );
        assert_eq!(verdict(&r), "pass", "{r}");
        r.pointer("/data/decisions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter(|d| d.get("subject").and_then(Value::as_str) == Some("bounds check"))
            .filter(|d| d.get("node").is_some_and(|n| !n.is_null()))
            .filter_map(|d| d.get("pass").and_then(Value::as_str).map(str::to_string))
            .collect()
    };

    let inside = passes("fn:second");
    assert!(
        inside.iter().any(|p| p == "relational"),
        "the function holding the only indexed access must report the \
         relational verdict about it, not only `range` and `bounds_dom`: {inside:?}"
    );
    let outside = passes("fn:first");
    assert!(
        !outside.iter().any(|p| p == "relational"),
        "the function with no indexed access must carry no relational verdict — \
         a node id borrowed from another numbering lands in whichever body \
         happens to hold that number: {outside:?}"
    );
}

#[test]
fn test_matrix_counts_an_allocation_whatever_allocator_it_goes_through() {
    // The metric counted `@malloc` and `@realloc` only, so an allocation that
    // went through any other entry read as none. That is not a rounding error
    // in a tool whose whole output is a difference: `unzeroed_alloc` decides
    // between `LibcUnzeroed` and `LibcZeroed`, so running without it turned one
    // `@malloc` into one `@calloc` and the cell reported
    // `allocations: 1 -> 0` — "disabling this pass removed an allocation",
    // the exact opposite of what happened.
    //
    // The program below allocates twice through two different entries: a
    // `new T[n]` buffer (malloc) and a zero-filled `T[N](0)` (calloc). A
    // metric blind to one of them reports 1.
    const TWO_ENTRIES: &str = "fn main() : i32 {\n\
                               \x20   var n : i64 = 0;\n\
                               \x20   for (i of 0..70000) { n = n + 1; }\n\
                               \x20   var big : i64[] = new i64[n];\n\
                               \x20   big[3] = 7;\n\
                               \x20   let v : i64 = big[3];\n\
                               \x20   drop big;\n\
                               \x20   var z : i64[70000] = i64[70000](0);\n\
                               \x20   z[5] = 1;\n\
                               \x20   if (v + z[5] != 8) { return 1; }\n\
                               \x20   return 0;\n\
                               }\n";
    let r = axle_mcp::call_tool(
        "axle_matrix",
        &json!({
            "stage": "llvm",
            "sources": [{ "label": "two", "inline": TWO_ENTRIES }],
            "configs": [{ "label": "O0", "opt": 0 }],
        }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    let c = cell(&r, "two", "O0");
    assert!(
        count(c, "allocations") >= 2,
        "both entries must be counted, not just the one spelled `malloc`: {c}"
    );
}

// ─── axle_own — the life of a binding ────────────────────────────────

/// A binding the compiler releases (a heap object whose scope ends here)
/// beside one it does not (a `string` handed back to the caller), so one
/// program exercises both answers.
const OWN: &str = "\
class Node {\n\
    pub(file) v : i32;\n\
    Node(v : i32) { self.v = v; }\n\
}\n\
\n\
fn label(n : i32) : i32 {\n\
    let owned : Node = new Node(n);\n\
    let alias : Node = owned;\n\
    return alias.v;\n\
}\n\
\n\
fn main() : void {\n\
    Console::println(label(1).toString());\n\
}\n";

#[test]
fn test_own_reports_a_binding_with_its_aliases() {
    let r = axle_mcp::call_tool("axle_own", &json!({ "inline": OWN, "fn": "label" }));
    assert_eq!(verdict(&r), "pass", "{r}");
    let locals = r
        .pointer("/data/functions/0/locals")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(!locals.is_empty(), "expected bindings in `label`: {r}");
    let owned = locals
        .iter()
        .find(|l| l.get("name").and_then(Value::as_str) == Some("owned"))
        .unwrap_or_else(|| panic!("no binding `owned`: {r}"));
    // `let alias = owned;` is the alias edge, reported from the source end.
    let aliased_by = owned
        .get("aliased_by")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        !aliased_by.is_empty(),
        "`owned` is aliased by `alias`, which the view must show: {r}"
    );
    // The escape analysis places this `Node` in the frame (`StackAlloc`), so
    // the binding's `Node*` type names no heap storage to release.
    assert_eq!(
        owned.get("owns_storage").and_then(Value::as_bool),
        Some(false)
    );
}

/// Every binding `label` declares is released by the compiler or owns no
/// heap storage: `owned` is placed on the stack by the escape analysis (a
/// `StackAlloc`, with no destructor to run), and `buf` is a static array in
/// the frame. So the `unreleased` view of this program must be **empty** — a
/// list that named either would be calling frame storage a leak, which is the
/// wolf a leak list must not cry.
const OWN_RELEASED: &str = "\
class Node {\n\
    pub(file) v : i32;\n\
    Node(v : i32) { self.v = v; }\n\
}\n\
\n\
fn label(n : i32) : i32 {\n\
    let owned : Node = new Node(n);\n\
    var buf : i32[4] = [1, 2, 3, 4];\n\
    return owned.v + buf[0];\n\
}\n\
\n\
fn main() : void {\n\
    Console::println(label(1).toString());\n\
}\n";

#[test]
fn test_own_unreleased_filter_is_empty_when_every_release_is_stamped_or_emitted() {
    let r = axle_mcp::call_tool(
        "axle_own",
        &json!({ "inline": OWN_RELEASED, "unreleased": true }),
    );
    assert_eq!(
        verdict(&r),
        "empty",
        "every binding in `label` is released or owns no heap storage: {r}"
    );
}

/// A name lent storage on one path, with no flag able to follow it, keeps no
/// release.
const OWN_LENT: &str = "\
class Node { pub v : i32; Node(v : i32) { self.v = v; } drop() {} }\n\
fn made(v : i32) : Node { return new Node(v); }\n\
fn f(c : i32, mut lent : Node) : i32 {\n\
    var n = made(1);\n\
    if (c > 0) { n = lent; }\n\
    let kept = n;\n\
    return n.v + kept.v;\n\
}\n\
fn main() : i32 { return f(0, made(2)); }\n";

#[test]
fn test_own_unreleased_binding_says_why_it_is_not_released() {
    let r = axle_mcp::call_tool(
        "axle_own",
        &json!({ "inline": OWN_LENT, "fn": "f", "local": "n", "unreleased": true }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    let why = r
        .pointer("/data/functions/0/locals/0/why_not_released")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        why.iter()
            .any(|line| line.get("why").and_then(Value::as_str) == Some("LoanNoFlagFollows")),
        "{r}"
    );
}

/// A struct made after an operand that acts, and whose result is another's, gets
/// no name, so no binding can show that it leaks.
const OWN_UNNAMED: &str = "\
class Node { pub v : i32; Node(v : i32) { self.v = v; } drop() {} }\n\
fn made(v : i32) : Node { return new Node(v); }\n\
struct Pack { item : Node; }\n\
fn pack(v : i32) : Pack { return Pack { item: made(v) }; }\n\
fn weigh(a : Node, b : Pack) : i32 { return a.v + b.item.v; }\n\
class Held { item : Node; Held() { self.item = new Node(0); }\n\
    pub fn view(self) : Node { return self.item; } }\n\
fn f(h : Held) : i32 { return weigh(h.view(), pack(1)); }\n\
fn main() : i32 { return f(new Held()) - 1; }\n";

#[test]
fn test_own_unreleased_lists_a_value_no_name_holds() {
    let r = axle_mcp::call_tool(
        "axle_own",
        &json!({ "inline": OWN_UNNAMED, "fn": "f", "unreleased": true }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    assert_eq!(
        r.pointer("/data/functions/0/unnamed/0/why")
            .and_then(Value::as_str),
        Some("TemporaryHasNoName"),
        "{r}"
    );
}

/// `n` is a field of `h`, and only `view` can say so.
const OWN_VIEWED: &str = "\
class Node { pub v : i32; Node(v : i32) { self.v = v; } drop() {} }\n\
class Holder { item : Node; Holder() { self.item = new Node(1); }\n\
    pub fn view(self) : Node { return self.item; } }\n\
fn f(h : Holder) : i32 { let n = h.view(); return n.v; }\n\
fn main() : i32 { return f(new Holder()) - 1; }\n";

#[test]
fn test_own_unreleased_binding_names_what_its_maker_could_not_say() {
    let r = axle_mcp::call_tool(
        "axle_own",
        &json!({ "inline": OWN_VIEWED, "fn": "f", "local": "n", "unreleased": true }),
    );
    let why = r
        .pointer("/data/functions/0/locals/0/why_not_released")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        why.iter()
            .any(|line| line.get("why").and_then(Value::as_str) == Some("ResultMayNameAnInput")),
        "{r}"
    );
}

/// A constant element count says nothing about where the buffer lives: one too
/// large for a frame slot is the heap's, and the view says it owns storage. A
/// small plain-scalar buffer routed to a frame slot owns none.
const OWN_BUFFERS: &str = "\
fn main() : i32 {\n\
    var big : i32[] = new i32[100000];\n\
    var small : i32[] = new i32[4];\n\
    big[0] = 1;\n\
    small[0] = 2;\n\
    return big[0] + small[0];\n\
}\n";

#[test]
fn test_own_a_constant_count_buffer_owns_storage_unless_routed_to_the_frame() {
    let r = axle_mcp::call_tool("axle_own", &json!({ "inline": OWN_BUFFERS, "fn": "main" }));
    assert_eq!(verdict(&r), "pass", "{r}");
    let locals = r
        .pointer("/data/functions/0/locals")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let owns = |name: &str| {
        locals
            .iter()
            .find(|l| l.get("name").and_then(Value::as_str) == Some(name))
            .unwrap_or_else(|| panic!("no binding `{name}`: {r}"))
            .get("owns_storage")
            .and_then(Value::as_bool)
    };
    assert_eq!(owns("big"), Some(true), "a heap buffer owns storage: {r}");
    assert_eq!(owns("small"), Some(false), "a frame slot owns none: {r}");
}

#[test]
fn test_own_unknown_function_reports_empty_not_failure() {
    let r = axle_mcp::call_tool("axle_own", &json!({ "inline": OWN, "fn": "nosuchfn" }));
    assert_eq!(verdict(&r), "empty", "{r}");
}

#[test]
fn test_own_on_a_rejected_program_fails_with_a_diagnostic() {
    let r = axle_mcp::call_tool("axle_own", &json!({ "inline": BAD }));
    assert_eq!(verdict(&r), "fail", "{r}");
}

/// Not every release is a statement. An FFI-owned `string` carries its
/// release as `HirLocal::owns_ffi_string` and codegen emits the free from
/// that field, so a view that read only the body reported every owned
/// string as leaked — the first version of this tool did, and a leak list
/// that cries wolf is one nobody reads twice.
#[test]
fn test_own_counts_the_stamped_string_free_as_a_release() {
    const STRINGS: &str = "\
fn main() : i32 {\n\
    let lowered : string = \"HELLO\".toLowerCase();\n\
    let joined : string = lowered + \"b\";\n\
    return (lowered.byteAt(0) as i32) + (joined.byteAt(0) as i32);\n\
}\n";

    let all = axle_mcp::call_tool("axle_own", &json!({ "inline": STRINGS, "fn": "main" }));
    assert_eq!(verdict(&all), "pass", "{all}");
    let locals = all
        .pointer("/data/functions/0/locals")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for name in ["lowered", "joined"] {
        let l = locals
            .iter()
            .find(|l| l.get("name").and_then(Value::as_str) == Some(name))
            .unwrap_or_else(|| panic!("no binding `{name}`: {all}"));
        assert_eq!(
            l.get("released").and_then(Value::as_bool),
            Some(true),
            "`{name}` is freed at scope exit off its stamp: {all}"
        );
    }

    // And the leak list must therefore be silent about them.
    let leaks = axle_mcp::call_tool(
        "axle_own",
        &json!({ "inline": STRINGS, "fn": "main", "unreleased": true }),
    );
    assert_eq!(
        verdict(&leaks),
        "empty",
        "no owned string leaks in this program: {leaks}"
    );
}

// ─── object sharing — which classes have several holders ──────────────

/// One element read out of a field array and stored into another: the object
/// has two holders, and the class must be counted. `Other` is unrelated to it.
const SHARED_ELEMENT: &str = "\
class Item {\n\
    pub n : i32;\n\
    Item(n : i32) { self.n = n; }\n\
    drop() { }\n\
}\n\
class Other {\n\
    pub n : i32;\n\
}\n\
class Holder {\n\
    a : Item[] = new Item[2];\n\
    b : Item[] = new Item[2];\n\
    pub fn fill(mut self) : void {\n\
        self.a[0] = new Item(1);\n\
        self.b[0] = self.a[0];\n\
    }\n\
}\n\
fn main() : i32 {\n\
    let h : Holder = new Holder();\n\
    h.fill();\n\
    let it : Item = new Item(5);\n\
    return it.n;\n\
}\n";

/// The same program with the second store handing over a fresh object.
const UNIQUE_ELEMENT: &str = "\
class Item {\n\
    pub n : i32;\n\
    Item(n : i32) { self.n = n; }\n\
    drop() { }\n\
}\n\
class Holder {\n\
    a : Item[] = new Item[2];\n\
    b : Item[] = new Item[2];\n\
    pub fn fill(mut self) : void {\n\
        self.a[0] = new Item(1);\n\
        self.b[0] = new Item(2);\n\
    }\n\
}\n\
fn main() : i32 {\n\
    let h : Holder = new Holder();\n\
    h.fill();\n\
    return 0;\n\
}\n";

fn class_record<'a>(r: &'a Value, name: &str) -> &'a Value {
    r.pointer("/data/classes")
        .and_then(Value::as_array)
        .and_then(|rows| {
            rows.iter()
                .find(|c| c.get("name").and_then(Value::as_str) == Some(name))
        })
        .unwrap_or_else(|| panic!("no class record `{name}`: {r}"))
}

#[test]
fn test_facts_reports_a_class_with_several_holders_as_counted() {
    let r = axle_mcp::call_tool("axle_facts", &json!({ "inline": SHARED_ELEMENT }));
    assert_eq!(verdict(&r), "pass", "{r}");
    let item = class_record(&r, "Item");
    assert_eq!(item.get("sharing").and_then(Value::as_str), Some("counted"));
    let because = item
        .get("because")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(because.len(), 1, "one store made it so: {item}");
    assert_eq!(
        because[0].get("function").and_then(Value::as_str),
        Some("Holder.fill")
    );
    assert_eq!(
        because[0].get("kind").and_then(Value::as_str),
        Some("ElementStore")
    );
    let other = class_record(&r, "Other");
    assert_eq!(other.get("sharing").and_then(Value::as_str), Some("sole"));
}

#[test]
fn test_facts_reports_handed_over_stores_as_sole() {
    let r = axle_mcp::call_tool("axle_facts", &json!({ "inline": UNIQUE_ELEMENT }));
    assert_eq!(verdict(&r), "pass", "{r}");
    let item = class_record(&r, "Item");
    assert_eq!(item.get("sharing").and_then(Value::as_str), Some("sole"));
    assert_eq!(
        item.get("because").and_then(Value::as_array).map(Vec::len),
        Some(0)
    );
}

#[test]
fn test_facts_class_records_are_byte_stable() {
    let first = axle_mcp::call_tool("axle_facts", &json!({ "inline": SHARED_ELEMENT }));
    let second = axle_mcp::call_tool("axle_facts", &json!({ "inline": SHARED_ELEMENT }));
    assert_eq!(
        first.pointer("/data/classes"),
        second.pointer("/data/classes")
    );
}

#[test]
fn test_own_marks_a_binding_of_a_counted_class() {
    let r = axle_mcp::call_tool(
        "axle_own",
        &json!({ "inline": SHARED_ELEMENT, "fn": "main" }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    let locals = r
        .pointer("/data/functions/0/locals")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let sharing = |name: &str| {
        locals
            .iter()
            .find(|l| l.get("name").and_then(Value::as_str) == Some(name))
            .and_then(|l| l.get("sharing"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    assert_eq!(sharing("it").as_deref(), Some("counted"), "{r}");
    assert_eq!(sharing("h").as_deref(), Some("sole"), "{r}");
}

#[test]
fn test_why_names_the_store_that_gave_a_class_a_second_holder() {
    let r = axle_mcp::call_tool(
        "axle_why",
        &json!({ "inline": SHARED_ELEMENT, "target": "not:sharing" }),
    );
    assert_eq!(verdict(&r), "pass", "{r}");
    let row = r
        .pointer("/data/declined/0")
        .unwrap_or_else(|| panic!("no refusal filed: {r}"));
    assert_eq!(
        row.pointer("/why").and_then(Value::as_str),
        Some("StoreNotProvenUnique")
    );
    assert!(
        row.pointer("/detail")
            .and_then(Value::as_str)
            .is_some_and(|d| d.contains("Item")),
        "the detail names the class: {row}"
    );
    let calm = axle_mcp::call_tool(
        "axle_why",
        &json!({ "inline": UNIQUE_ELEMENT, "target": "not:sharing" }),
    );
    assert_eq!(verdict(&calm), "empty", "{calm}");
}
