//! Layer: L4 — Handlers.
//!
//! The tool registry: the `tools/list` schema catalogue and the
//! `tools/call` name→handler dispatch. Every compile tool takes a unified
//! `input` (exactly one of `inline` / `file` / `project`); every response
//! is the verdict-first [`Envelope`].
//!
//! Entry: `list_json` (catalogue) and `call` (dispatch), used by the
//! protocol layer.

mod handlers;
mod health;

use crate::envelope::{Envelope, Verdict};
use crate::error_model::ErrorInfo;
use crate::sandbox;
use serde_json::{json, Map, Value};

/// The object-schema `properties` for a compile tool: the three input
/// shapes plus any tool-specific keys.
fn input_props(extra: &[(&str, Value)]) -> Value {
    let mut map = Map::new();
    map.insert(
        "inline".to_string(),
        json!({ "type": "string", "description": "Axle source code, inline" }),
    );
    map.insert(
        "file".to_string(),
        json!({ "type": "string", "description": "path to a single .axle file" }),
    );
    map.insert(
        "project".to_string(),
        json!({ "type": "string", "description": "path to a project directory holding axle.toml" }),
    );
    for (key, value) in extra {
        map.insert((*key).to_string(), value.clone());
    }
    Value::Object(map)
}

fn tool(name: &str, description: &str, properties: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": { "type": "object", "properties": properties },
    })
}

/// The `tools/list` catalogue. Each description tells the agent the
/// token-economy contract: verdict-first, filtered by `mode`.
pub fn list_json() -> Value {
    let opt = json!({ "type": "integer", "minimum": 0, "maximum": 3, "description": "codegen optimisation level (0..3), default 0" });
    let mode_hir = json!({ "type": "string", "description": "summary (default) | fn:<name> | why:<name> | spy | full | full-decisions" });
    let mode_llvm = json!({ "type": "string", "description": "summary (default) | fn:<name> | grep:<pattern> | full" });
    let mode_ast =
        json!({ "type": "string", "description": "summary (default) | decl:<name> | full" });
    let budget = json!({ "type": "integer", "description": "byte budget for a `full` dump before truncation (default 14000)" });
    let grep_max = json!({ "type": "integer", "description": "max grep hits returned in one page (default 200)" });

    json!([
        tool(
            "axle_check",
            "Analyse Axle code with sema only (fast, no codegen). Returns verdict + structured diagnostics {code, span, hint}. Cheapest feedback loop.",
            input_props(&[]),
        ),
        tool(
            "axle_build",
            "Compile Axle to an artefact. `emit`: binary (default) | object | bitcode. Returns the artefact path + any codegen diagnostics.",
            input_props(&[
                ("emit", json!({ "type": "string", "enum": ["binary", "object", "bitcode"], "description": "artefact kind, default binary" })),
                ("opt", opt.clone()),
                ("out", json!({ "type": "string", "description": "output path; default is a sandbox file" })),
            ]),
        ),
        tool(
            "axle_run",
            "Compile Axle and execute the binary, bounded (hard timeout, drained + capped output). Returns exit code + stdout/stderr. Understand what the code does.",
            input_props(&[
                ("opt", opt.clone()),
                ("args", json!({ "type": "array", "items": { "type": "string" }, "description": "program arguments" })),
                ("stdin", json!({ "type": "string", "description": "data piped to the program's stdin" })),
                ("timeout_ms", json!({ "type": "integer", "description": "execution timeout in ms, default 10000" })),
            ]),
        ),
        tool(
            "axle_hir",
            "Inspect the analysed HIR, filtered. `mode`: summary (per-function counts, locals split immutable/mutable, plus globals & types) | fn:<name> (one function) | why:<name> (that function annotated with what sema DECIDED about it — bounds-check verdict, element-count source, narrowing witness — and which pass proved each, where the field records it) | spy (every read/write site of a binding — needs `fn`+`name`) | full (bounded) | full-decisions (full, annotated). Never dumps the whole program blindly.",
            input_props(&[
                ("mode", mode_hir),
                ("budget", budget.clone()),
                ("fn", json!({ "type": "string", "description": "spy mode: the function to search in" })),
                ("name", json!({ "type": "string", "description": "spy mode: the binding (local/param/global) to track" })),
            ]),
        ),
        tool(
            "axle_llvm",
            "Compile to LLVM IR and return a FILTERED view — never the whole .ll. `mode`: summary (per-fn instruction/block counts) | fn:<name> | grep:<pattern> (matching lines with line numbers) | full (bounded).",
            input_props(&[
                ("mode", mode_llvm),
                ("opt", opt.clone()),
                ("budget", budget.clone()),
                ("max", grep_max.clone()),
            ]),
        ),
        tool(
            "axle_ast",
            "Inspect the parsed AST, filtered (lex+parse only, pre-sema). `mode`: summary (declarations) | decl:<name> | full (bounded). Single-source only (inline | file).",
            input_props(&[("mode", mode_ast), ("budget", budget)]),
        ),
        tool(
            "axle_trace",
            "The path the compiler took: every pass that ran, in order, with its time and a tally of what it concluded (applied) against what it refused (declined). `pass`: a substring filter. A pass that decided nothing still appears — 'ran and concluded nothing' distinguishes a pass that declined everywhere from one that never saw the shape. Use axle_why for the per-site records.",
            input_props(&[
                ("pass", json!({ "type": "string", "description": "substring filter on the pass label; omit for all" })),
                ("max", grep_max.clone()),
            ]),
        ),
        tool(
            "axle_matrix",
            "A/B/C/D/E: compile N sources under M configurations and report ONLY what differs. `sources`: [{label?, inline|file}]. `configs`: [{label?, opt?: 0..3, without?: [transform labels]}] — `without` runs the pipeline with those HIR transforms OFF, which is how you attribute an effect to a pass instead of guessing (disable `licm`, see what changed). Each cell reports counts as a delta from the baseline; identical cells report nothing. `stage` picks what is counted: llvm (instructions, bounds traps, nsw truncs, exception polls, allocations, nullable boxes) or hir (nodes, arithmetic, literals, calls, checked/elided indices, allocations). Read both — a sema transform the LLVM pipeline redoes moves the HIR and leaves the IR identical, so llvm alone cannot separate a pass that does nothing from a pass whose work the LLVM pipeline redoes. An unknown transform label or stage is rejected, never ignored.",
            json!({
                "type": "object",
                "properties": {
                    "sources": { "type": "array", "description": "[{label?, inline|file}] — the code variants to compare" },
                    "configs": { "type": "array", "description": "[{label?, opt?: 0..3, without?: [\"licm\", \"cse\", ...]}] — defaults to a single -O0 run" },
                    "stage": { "type": "string", "description": "llvm (default) | hir — what each cell counts" },
                },
                "required": ["sources"],
            }),
        ),
        tool(
            "axle_why",
            "Why the compiler did — or did NOT do — a thing. Answers from what THIS compilation recorded, not a re-derivation. `target`: summary (what was decided, by pass and subject) | not:<subject> (every refusal, each naming the missing premise and what would supply it — e.g. not:bounds, not:div, not:* ) | fn:<name> (every decision inside one function) | ir:<ssa-name> (the HIR node behind an emitted value, and what was decided about it). Reports conclusions, never dumps.",
            input_props(&[
                ("target", json!({ "type": "string", "description": "summary (default) | not:<subject> | fn:<name> | ir:<ssa-name>" })),
                ("max", grep_max),
            ]),
        ),
        tool(
            "axle_facts",
            "The sema facts codegen reads for each function: may_throw, uses_arena, inline_hint, returns_owned_string, effective_return_type, throws. `fn`: one function, else all.",
            input_props(&[("fn", json!({ "type": "string", "description": "restrict to one function by name" }))]),
        ),
        tool(
            "axle_verify",
            "Re-parse the emitted LLVM IR in a fresh context and run module.verify() — an independent validity check that also catches textual-IR round-trip failures.",
            input_props(&[("opt", opt)]),
        ),
        tool(
            "axle_expect_fail",
            "Assert the input fails with the expected Exxxx codes (compile_fail fixture authoring). `expect`: list of codes; `strict`: require exact-set equality, else subset. Verdict pass when it fails as expected.",
            input_props(&[
                ("expect", json!({ "type": "array", "items": { "type": "string" }, "description": "expected error codes, e.g. [\"E0002\"]" })),
                ("strict", json!({ "type": "boolean", "description": "exact-set match (default false = expected ⊆ emitted)" })),
            ]),
        ),
        tool(
            "sandbox_new",
            "Create a disposable sandbox directory under the OS temp dir (<tmp>/axle-mcp/<session>/). Returns its path. `session` optional (auto-generated if omitted).",
            json!({ "session": { "type": "string", "description": "session name (safe component); auto-generated if omitted" } }),
        ),
        tool(
            "sandbox_write",
            "Write a disposable .axle file into a session sandbox.",
            json!({
                "session": { "type": "string", "description": "session name" },
                "name": { "type": "string", "description": "file name (safe component, e.g. repro.axle)" },
                "source": { "type": "string", "description": "file contents" },
            }),
        ),
        tool(
            "sandbox_list",
            "List a session's files, or every session when `session` is omitted.",
            json!({ "session": { "type": "string" } }),
        ),
        tool(
            "sandbox_clean",
            "Purge one session, or the whole sandbox tree when `session` is omitted. Never touches anything outside the sandbox root.",
            json!({ "session": { "type": "string" } }),
        ),
        tool(
            "axle_doctor",
            "Is the environment sound? Sema + codegen a known-good canary and fold in stdlib freshness. Call at session start and on the first TOOLCHAIN error.",
            json!({}),
        ),
        tool(
            "axle_stdlib_freshness",
            "Do the stdlib sources on disk still match the bitcode baked into this axle-mcp binary? Content-addressed (a touch/checkout alone never reports stale). Detects the silent-stale scam. Suggests the rebuild command.",
            json!({}),
        ),
        tool(
            "axle_restart",
            "Exit the server so the client relaunches it — picks up a rebuilt axle-mcp binary (the compiler is linked in-process, so a rebuild only takes effect on a fresh process). Rebuild first (`cargo build -p axle_mcp`), then call this after any compiler-crate change to refresh the introspection tools.",
            json!({}),
        ),
    ])
}

/// Dispatch a `tools/call` to its handler.
pub fn call(name: &str, args: &Value) -> Envelope {
    match name {
        "axle_check" => handlers::check(args),
        "axle_build" => handlers::build(args),
        "axle_run" => handlers::run(args),
        "axle_hir" => handlers::hir(args),
        "axle_llvm" => handlers::llvm(args),
        "axle_ast" => handlers::ast(args),
        "axle_facts" => handlers::facts(args),
        "axle_why" => handlers::why(args),
        "axle_matrix" => handlers::matrix(args),
        "axle_trace" => handlers::trace(args),
        "axle_verify" => handlers::verify(args),
        "axle_expect_fail" => handlers::expect_fail(args),
        "sandbox_new" => sandbox::new_session(args),
        "sandbox_write" => sandbox::write(args),
        "sandbox_list" => sandbox::list(args),
        "sandbox_clean" => sandbox::clean(args),
        "axle_doctor" => health::doctor(args),
        "axle_stdlib_freshness" => health::stdlib_freshness(args),
        "axle_restart" => health::restart(args),
        other => Envelope::new(Verdict::Fail, format!("unknown tool `{other}`")).with_error(
            ErrorInfo::tool("E_UNKNOWN_TOOL", format!("no such tool `{other}`")),
        ),
    }
}
