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

use serde_json::{json, Map, Value};

use crate::envelope::{Envelope, Verdict};
use crate::error_model::ErrorInfo;
use crate::opt_arg::HIGHEST_OPT;
use crate::sandbox;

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
    map.insert(
        "target_cpu".to_string(),
        json!({ "type": "string", "description": "as `axle build --target-cpu`: an LLVM CPU name (x86-64-v3, znver4, ...) or `native`; default is the portable baseline. Sema plans lanes and the fusing licence for it, and the emit uses it" }),
    );
    map.insert(
        "target_features".to_string(),
        json!({ "type": "string", "description": "as `axle build --target-features`, e.g. `+avx2,+fma`" }),
    );
    for (key, value) in extra {
        map.insert((*key).to_string(), value.clone());
    }
    Value::Object(map)
}

/// A catalogue entry. `properties` is the object-schema **properties map**
/// — the wrapping `{"type":"object","properties":…}` is added here, so a
/// call site that passes a whole schema double-wraps it and the client
/// then reads `"type"` / `"required"` as property *names*, which fails
/// `tools/list` validation for the entire catalogue.
fn tool(name: &str, description: &str, properties: Value) -> Value {
    tool_required(name, description, properties, &[])
}

/// [`tool`] with mandatory keys — the only way to express `required`,
/// which the properties map cannot carry.
fn tool_required(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    let mut schema = json!({ "type": "object", "properties": properties });
    if !required.is_empty() {
        if let Some(obj) = schema.as_object_mut() {
            obj.insert("required".to_string(), json!(required));
        }
    }
    json!({ "name": name, "description": description, "inputSchema": schema })
}

/// The `tools/list` catalogue. Each description tells the agent the
/// token-economy contract: verdict-first, filtered by `mode`.
pub fn list_json() -> Value {
    let opt = json!({
        "type": "integer",
        "minimum": 0,
        "maximum": HIGHEST_OPT,
        "description": format!("codegen optimisation level (0..{HIGHEST_OPT}), default 0"),
    });
    let mode_hir = json!({ "type": "string", "description": "summary (default) | fn:<name> | why:<name> | spy | full | full-decisions" });
    let mode_llvm = json!({ "type": "string", "description": "summary (default) | fn:<name> | grep:<pattern> | full" });
    let mode_ast =
        json!({ "type": "string", "description": "summary (default) | decl:<name> | full" });
    let budget = json!({ "type": "integer", "description": "byte budget for a `full` dump before truncation (default 14000)" });
    let grep_max = json!({ "type": "integer", "description": "max grep hits returned in one page (default 200)" });

    json!([
        tool(
            "axle_check",
            "Analyse Axle code with sema only (fast, no codegen). Returns verdict + structured diagnostics {code, span, hint}. Cheapest feedback loop. With `deep: true` it also lowers the program to LLVM IR (no optimisation, no link) and verifies the module, so a program sema accepts and codegen would refuse fails here instead of at the first build; slower.",
            input_props(&[(
                "deep",
                json!({ "type": "boolean", "description": "after sema, lower to LLVM IR and run module.verify(); default false" }),
            )]),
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
            "axle_fmt",
            "Format Axle source into the one canonical layout (`axle fmt`, format-on-save and this tool agree). `mode`: check (verdict only, the cheapest loop) | diff (what would change, as a +/- line script) | full (the formatted text). Config comes from the file's owning project's [fmt] table; source that does not lex/parse is returned untouched with its diagnostics, never rewritten. Single-source only (inline | file).",
            json!({
                "inline": { "type": "string", "description": "Axle source code, inline" },
                "file": { "type": "string", "description": "path to a single .axle file — its owning project sets the config" },
                "mode": { "type": "string", "description": "check (default) | diff | full" },
            }),
        ),
        tool(
            "axle_trace",
            "The path the compiler took: every pass that ran, in order, with its time and a tally of what it concluded (applied) against what it refused (declined). `pass`: a substring filter. A pass that decided nothing still appears — 'ran and concluded nothing' distinguishes a pass that declined everywhere from one that never saw the shape. Use axle_why for the per-site records.",
            input_props(&[
                ("pass", json!({ "type": "string", "description": "substring filter on the pass label; omit for all" })),
                ("max", grep_max.clone()),
            ]),
        ),
        tool_required(
            "axle_matrix",
            "A/B/C/D/E: compile N sources under M configurations and report ONLY what differs. `sources`: [{label?, inline|file|project}]. `configs`: [{label?, opt?: 0..3, target_cpu?, target_features?, without?: [transform labels]}] — `target_cpu` / `target_features` make the target an axis, planned by sema and emitted by codegen as `axle build` does (`x86-64-v3` has FMA, the baseline does not); `without` runs the pipeline with those HIR transforms OFF, which is how you attribute an effect to a pass instead of guessing (disable `licm`, see what changed). Each cell reports counts as a delta from the baseline; identical cells report nothing. `stage` picks what is counted: llvm (instructions, bounds traps, nsw truncs, exception polls, allocations, nullable boxes) or hir (nodes, arithmetic, literals, calls, checked/elided indices, allocations). Read both — a sema transform the LLVM pipeline redoes moves the HIR and leaves the IR identical, so llvm alone cannot separate a pass that does nothing from a pass whose work the LLVM pipeline redoes. An unknown transform label or stage is rejected, never ignored.",
            json!({
                "sources": { "type": "array", "items": { "type": "object" }, "description": "[{label?, inline|file|project}] — the code variants to compare" },
                "configs": { "type": "array", "items": { "type": "object" }, "description": "[{label?, opt?: 0..3, target_cpu?, target_features?, without?: [\"licm\", \"cse\", ...]}] — defaults to a single -O0 run" },
                "stage": { "type": "string", "description": "llvm (default) | hir — what each cell counts" },
            }),
            &["sources"],
        ),
        tool(
            "axle_why",
            "Why the compiler did — or did NOT do — a thing. Answers from what THIS compilation recorded, not a re-derivation. `target`: summary (what was decided, by pass and subject) | not:<subject> (every refusal, each naming the missing premise and what would supply it — e.g. not:bounds, not:div, not:prefetch, not:* ) | fn:<name> (every decision inside one function) | ir:<ssa-name> (the HIR node behind an emitted value, and what was decided about it). Reports conclusions, never dumps.",
            input_props(&[
                ("target", json!({ "type": "string", "description": "summary (default) | not:<subject> | fn:<name> | ir:<ssa-name>" })),
                ("max", grep_max),
            ]),
        ),
        tool(
            "axle_facts",
            "The sema facts codegen reads for each function: may_throw, uses_arena, inline_hint, returns_owned_string, effective_return_type, throws, and the lowering stamps (link_symbol, upsert_role, intrinsic, atomic_lowering). The record destructures `HirFunction` with no `..`, so a field added there fails the build until it is named or explicitly dropped. `fn`: one function, else all.",
            input_props(&[("fn", json!({ "type": "string", "description": "restrict to one function by name" }))]),
        ),
        tool(
            "axle_own",
            "The life of a VARIABLE, not of a function: for each binding, what aliases it, which \
             call and constructor sites it was handed to, and where — if anywhere — it is \
             released. `unreleased`: true reports only bindings that own storage and carry no \
             release, which is the leak list. `fn` / `local` narrow it. Releases are the \
             statements the compiler inserted (DropOwnedObject, FreeArray, DropArray, StringFree, \
             DropEnumPayload, CloseStdlibHandle, CancelFutureHandle, StackDtor) plus a `free` \
             written by hand, so a compiler-decided release and an author's read the same. An \
             unreleased owning binding is not automatically a bug: the conservative default leaks \
             rather than risk a double free, so this is the list of places the compiler declined \
             to prove ownership, each with `why_not_released`: the refusals the decision journal \
             filed about it (empty when none was filed, as for a value handed to a new holder). \
             `unnamed` lists the values a function computes and never releases because no name \
             holds them. A double release is not listed: the compiler records one \
             release per allocation and refuses a second.",
            input_props(&[
                ("fn", json!({ "type": "string", "description": "restrict to one function by name" })),
                ("local", json!({ "type": "string", "description": "substring filter on the binding name" })),
                ("unreleased", json!({ "type": "boolean", "description": "only owning bindings with no release" })),
            ]),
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
            &format!(
                "Exit the server so the client relaunches it — picks up a rebuilt axle-mcp binary (the compiler is linked in-process, so a rebuild only takes effect on a fresh process). Rebuild first (`{}`), then call this after any compiler-crate change to refresh the introspection tools.",
                health::REBUILD_COMMAND
            ),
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
        "axle_fmt" => handlers::format(args),
        "axle_facts" => handlers::facts(args),
        "axle_own" => handlers::own(args),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The catalogue is validated by the client as one document: a single
    /// malformed `inputSchema` fails `tools/list` outright and the whole
    /// server surfaces as "connected · tools fetch failed" — every tool
    /// gone, not just the offending one. So the shape of each entry is
    /// asserted for all of them, not sampled.
    #[test]
    fn test_list_json_every_input_schema_is_a_wellformed_object_schema() {
        let catalogue = list_json();
        let tools = catalogue
            .as_array()
            .expect("list_json returns a JSON array");
        assert!(!tools.is_empty(), "the catalogue must not be empty");

        for entry in tools {
            let name = entry["name"]
                .as_str()
                .expect("every tool has a string name");
            let schema = entry
                .get("inputSchema")
                .and_then(Value::as_object)
                .unwrap_or_else(|| panic!("`{name}`: inputSchema must be an object"));

            assert_eq!(
                schema.get("type").and_then(Value::as_str),
                Some("object"),
                "`{name}`: inputSchema.type must be \"object\""
            );

            let props = schema
                .get("properties")
                .and_then(Value::as_object)
                .unwrap_or_else(|| panic!("`{name}`: inputSchema.properties must be an object"));

            // A whole schema passed where a properties map was expected
            // lands its own `type` / `required` keys here, as strings and
            // arrays rather than sub-schemas — the double-wrap signature.
            for (key, sub) in props {
                let sub = sub.as_object().unwrap_or_else(|| {
                    panic!("`{name}`: property `{key}` must be a schema object, found {sub}")
                });
                assert!(
                    sub.contains_key("type"),
                    "`{name}`: property `{key}` declares no type"
                );
            }

            // `required` is optional, but when present it names properties
            // that exist — a stale name silently makes a key unfillable.
            if let Some(required) = schema.get("required") {
                let required = required
                    .as_array()
                    .unwrap_or_else(|| panic!("`{name}`: required must be an array"));
                for key in required {
                    let key = key
                        .as_str()
                        .unwrap_or_else(|| panic!("`{name}`: required entries must be strings"));
                    assert!(
                        props.contains_key(key),
                        "`{name}`: required key `{key}` is not among the declared properties"
                    );
                }
            }
        }
    }

    /// `axle_matrix` is the entry that carries `required`, and the one
    /// whose double-wrapped schema took the whole catalogue down. Its
    /// keys are asserted by name so a regression names itself.
    #[test]
    fn test_list_json_matrix_declares_sources_configs_stage_and_requires_sources() {
        let catalogue = list_json();
        let matrix = catalogue
            .as_array()
            .and_then(|tools| tools.iter().find(|t| t["name"] == "axle_matrix"))
            .expect("axle_matrix is in the catalogue");

        let props = matrix["inputSchema"]["properties"]
            .as_object()
            .expect("axle_matrix declares a properties object");
        for key in ["sources", "configs", "stage"] {
            assert!(props.contains_key(key), "axle_matrix lost property `{key}`");
        }
        assert_eq!(
            matrix["inputSchema"]["required"],
            json!(["sources"]),
            "axle_matrix must require `sources`"
        );
    }
}
