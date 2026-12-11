//! Layer: L4 — Handlers.
//!
//! The compile / introspect / run tool bodies. Each resolves the request
//! into an analysed [`crate::compile::Unit`] and then answers: `check`
//! stops at sema; `build` emits an artefact; `run` executes it bounded;
//! `hir` / `llvm` / `facts` return a filtered view; `fmt` answers the
//! formatter's verdict without a compile.
//!
//! Entry: called by the dispatcher in [`super`].

mod fmt;

pub(super) use fmt::format;

use std::collections::BTreeSet;
use std::env::consts;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, process};

use serde_json::{json, Value};

use axle_codegen::{FinalArtifact, OptLevel};
use axle_common::Profiler;
use axle_hir_core::decision;

use crate::compile::{
    codegen_fail, compile_input, compile_input_profiled, compile_input_without, make_compiler,
    parse_only, Unit,
};
use crate::envelope::{Envelope, Verdict};
use crate::error_model::ErrorInfo;
use crate::introspect::Budget;
use crate::{exec, introspect, sandbox};

static BUILD_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Codegen optimisation level from the request's `opt` (0..3), default 0.
fn opt_level(args: &Value) -> OptLevel {
    let level = args.get("opt").and_then(Value::as_u64).unwrap_or(0);
    OptLevel::from_u8(level.min(u64::from(u8::MAX)) as u8)
}

/// A boolean switch of the request: absent is `false`, and a value of any other
/// type is refused. Reading a mistyped `"deep": "true"` as `false` would answer
/// the cheap question while the caller believes the expensive one was asked.
fn flag(args: &Value, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None => Ok(false),
        Some(Value::Bool(on)) => Ok(*on),
        Some(other) => Err(format!("`{key}` must be true or false, got {other}")),
    }
}

/// `axle_check` — sema only, the cheapest feedback loop; with `deep: true`,
/// also lower the program to LLVM IR with no optimisation and verify the module,
/// so a program sema accepts and codegen would refuse fails here.
pub fn check(args: &Value) -> Envelope {
    let deep = match flag(args, "deep") {
        Ok(deep) => deep,
        Err(message) => return sandbox::bad_arg(message),
    };
    let unit = match compile_input(args) {
        Ok(unit) => unit,
        Err(fail) => return fail.into_envelope(),
    };
    let functions = unit.hir.functions.len();
    if !deep {
        return Envelope::pass(format!("compile OK — {functions} function(s)"));
    }
    match make_compiler("mcp_check", OptLevel::O0).verify_lowering(&unit.hir) {
        Ok(()) => Envelope::pass(format!(
            "compile OK — {functions} function(s), lowering verified"
        )),
        Err(errors) => codegen_fail(&errors, &unit.source),
    }
}

/// `axle_hir` — a filtered HIR view (summary | fn:<name> | full).
pub fn hir(args: &Value) -> Envelope {
    let mode = args
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("summary");
    if mode == "spy" {
        // The spy answers where the source reads a binding, and `const_fold`
        // replaces a read of an integer `const` with its value: left in, it
        // would erase the very sites asked about.
        return match compile_input_without(args, &[axle_sema::Transform::ConstFold]) {
            Ok(unit) => spy_hir(&unit, args),
            Err(fail) => fail.into_envelope(),
        };
    }
    let unit = match compile_input(args) {
        Ok(u) => u,
        Err(fail) => return fail.into_envelope(),
    };
    introspect::hir::render(&unit, mode, &Budget::from_args(args))
}

/// `axle_hir { mode: "spy" }` — resolve the `fn` + `name` args and track
/// read/write sites of that binding. Missing args are a TOOL-class error.
fn spy_hir(unit: &Unit, args: &Value) -> Envelope {
    let (Some(fn_name), Some(binding)) = (
        args.get("fn").and_then(Value::as_str),
        args.get("name").and_then(Value::as_str),
    ) else {
        return Envelope::new(
            Verdict::Fail,
            "spy mode requires `fn` and `name`".to_string(),
        )
        .with_error(ErrorInfo::tool(
            "E_BAD_ARGS",
            "spy requires `fn` (function) and `name` (binding)",
        ));
    };
    introspect::spy::render(unit, fn_name, binding, &Budget::from_args(args))
}

/// `axle_llvm` — a filtered `.ll` view (summary | fn:<name> | grep:<p> | full).
pub fn llvm(args: &Value) -> Envelope {
    let unit = match compile_input(args) {
        Ok(u) => u,
        Err(fail) => return fail.into_envelope(),
    };
    let mode = args
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("summary");
    introspect::llvm::render(&unit, mode, opt_level(args), &Budget::from_args(args))
}

/// `axle_ast` — a filtered AST view (summary | decl:<name> | full).
/// Single-source only (inline | file); projects go through `axle_hir`.
pub fn ast(args: &Value) -> Envelope {
    let (source, path) = if let Some(s) = args.get("inline").and_then(Value::as_str) {
        (s.to_string(), "<inline>.axle".to_string())
    } else if let Some(f) = args.get("file").and_then(Value::as_str) {
        match fs::read_to_string(f) {
            Ok(c) => (c, f.to_string()),
            Err(e) => {
                return Envelope::new(Verdict::Fail, format!("cannot read `{f}`: {e}"))
                    .with_error(ErrorInfo::tool("E_BAD_INPUT", format!("{e}")))
            }
        }
    } else if args.get("project").is_some() {
        return Envelope::new(
            Verdict::Fail,
            "axle_ast: use inline|file (for a project, use axle_hir)".to_string(),
        )
        .with_error(ErrorInfo::tool(
            "E_BAD_INPUT",
            "ast supports inline|file, not project",
        ));
    } else {
        return Envelope::new(Verdict::Fail, "input required (inline|file)".to_string())
            .with_error(ErrorInfo::tool("E_BAD_INPUT", "missing inline|file"));
    };
    let program = match parse_only(&source, &path) {
        Ok(p) => p,
        Err(fail) => return fail.into_envelope(),
    };
    let mode = args
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("summary");
    introspect::ast::render(&program, mode, &Budget::from_args(args))
}

/// `axle_verify` — re-parse the emitted IR and run `module.verify()`.
pub fn verify(args: &Value) -> Envelope {
    let unit = match compile_input(args) {
        Ok(u) => u,
        Err(fail) => return fail.into_envelope(),
    };
    introspect::verify::render(&unit, opt_level(args))
}

/// `axle_expect_fail` — assert the input fails with (exactly, if `strict`)
/// the expected `Exxxx` codes. Powers `compile_fail` fixture authoring.
pub fn expect_fail(args: &Value) -> Envelope {
    let expected: Vec<String> = args
        .get("expect")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if expected.is_empty() {
        return Envelope::new(
            Verdict::Fail,
            "`expect` requires at least one code".to_string(),
        )
        .with_error(ErrorInfo::tool(
            "E_BAD_ARGS",
            "expect must be a non-empty list of codes",
        ));
    }
    let strict = match flag(args, "strict") {
        Ok(strict) => strict,
        Err(message) => return sandbox::bad_arg(message),
    };

    match compile_input(args) {
        Ok(_) => Envelope::new(
            Verdict::Fail,
            "expected a failure, but the code compiles cleanly".to_string(),
        )
        .with_data(json!({ "expected": expected, "got": [] }))
        .with_error(ErrorInfo::domain(
            "NO_ERROR",
            "the program should have failed",
        )),
        Err(fail) => {
            let got = fail.codes();
            let got_set: BTreeSet<&str> = got.iter().map(String::as_str).collect();
            let exp_set: BTreeSet<&str> = expected.iter().map(String::as_str).collect();
            let matched = if strict {
                got_set == exp_set
            } else {
                exp_set.is_subset(&got_set)
            };
            if matched {
                Envelope::pass(format!(
                    "expected failure confirmed ({})",
                    expected.join(", ")
                ))
                .with_data(json!({ "got": got }))
            } else {
                Envelope::new(Verdict::Fail, "emitted codes != expected".to_string())
                    .with_data(json!({ "expected": expected, "got": got, "strict": strict }))
            }
        }
    }
}

/// `axle_facts` — the sema stamps for every function, or one by name.
pub fn facts(args: &Value) -> Envelope {
    let unit = match compile_input(args) {
        Ok(u) => u,
        Err(fail) => return fail.into_envelope(),
    };
    let fn_filter = args.get("fn").and_then(Value::as_str);
    introspect::facts::render(&unit, fn_filter)
}

/// `axle_own` — the life of each binding: aliases, hand-offs, releases.
///
/// Reads the analysed HIR and reports; it records no decision of its own, so
/// unlike `axle_why` / `axle_trace` it needs no journal and cannot be blocked
/// by one already being live.
pub fn own(args: &Value) -> Envelope {
    let unreleased_only = match flag(args, "unreleased") {
        Ok(on) => on,
        Err(message) => return sandbox::bad_arg(message),
    };
    let unit = match compile_input(args) {
        Ok(u) => u,
        Err(fail) => return fail.into_envelope(),
    };
    let filter = introspect::own::Filter {
        function: args.get("fn").and_then(Value::as_str),
        local: args.get("local").and_then(Value::as_str),
        unreleased_only,
    };
    introspect::own::render(&unit, &filter)
}

/// The one answer both recording tools give when the journal is busy.
///
/// The journal refuses to nest rather than sharing a log, so a caller that
/// finds one live has to say so rather than return a log it does not own.
fn recorder_busy() -> Envelope {
    Envelope::new(
        Verdict::Blocked,
        "a decision recorder is already live on this thread".to_string(),
    )
}

/// `axle_why` — what the compiler decided here, and what it refused.
///
/// The compile runs with the decision journal live, so the answer is what this
/// very compilation concluded rather than a re-derivation of it.
pub fn why(args: &Value) -> Envelope {
    let Some(recorder) = decision::recorder() else {
        return recorder_busy();
    };
    let unit = compile_input(args);
    let log = recorder.take();
    let unit = match unit {
        Ok(u) => u,
        Err(fail) => return fail.into_envelope(),
    };
    let target = args.get("target").and_then(Value::as_str).unwrap_or("");
    introspect::why::render(&unit, &log, target, &introspect::Budget::from_args(args))
}

/// `axle_trace` — which passes ran, in order, and what each concluded.
pub fn trace(args: &Value) -> Envelope {
    let Some(recorder) = decision::recorder() else {
        return recorder_busy();
    };
    let prof = Profiler::new(None);
    let unit = compile_input_profiled(args, Some(&prof));
    let log = recorder.take();
    if let Err(fail) = unit {
        return fail.into_envelope();
    }
    let filter = args.get("pass").and_then(Value::as_str).unwrap_or("");
    introspect::trace::render(&prof, &log, filter, &introspect::Budget::from_args(args))
}

/// `axle_matrix` — N sources × M configurations, reporting only what differs.
pub fn matrix(args: &Value) -> Envelope {
    introspect::matrix::render(args)
}

/// `axle_run` — compile then execute the binary, bounded.
pub fn run(args: &Value) -> Envelope {
    let unit = match compile_input(args) {
        Ok(u) => u,
        Err(fail) => return fail.into_envelope(),
    };
    exec::run(&unit, opt_level(args), args)
}

/// Resolve the output path for `build`: an explicit `out`, or a generated
/// name in the sandbox `build/` directory keyed by emit extension. The
/// error is the raw I/O message so the caller frames the envelope.
fn resolve_out(args: &Value, emit: &str) -> Result<PathBuf, String> {
    if let Some(out) = args.get("out").and_then(Value::as_str) {
        return Ok(PathBuf::from(out));
    }
    let dir = sandbox::base_dir().join("build");
    fs::create_dir_all(&dir).map_err(|e| format!("{e}"))?;
    let ext = match emit {
        "object" => ".o",
        "bitcode" => ".bc",
        _ => consts::EXE_SUFFIX,
    };
    let nonce = BUILD_COUNTER.fetch_add(1, Ordering::Relaxed);
    Ok(dir.join(format!("axle_build_{}_{}{}", process::id(), nonce, ext)))
}

/// `axle_build` — full pipeline to a binary / object / bitcode artefact.
pub fn build(args: &Value) -> Envelope {
    let unit = match compile_input(args) {
        Ok(u) => u,
        Err(fail) => return fail.into_envelope(),
    };
    let emit = args.get("emit").and_then(Value::as_str).unwrap_or("binary");
    let out = match resolve_out(args, emit) {
        Ok(p) => p,
        Err(io) => {
            return Envelope::new(Verdict::Broken, format!("sandbox unavailable: {io}"))
                .with_error(ErrorInfo::toolchain("E_SANDBOX_IO", io))
        }
    };
    let compiler = make_compiler("mcp_build", opt_level(args));
    let result = match emit {
        // Only the linked-executable emit carries the final-exe intent
        // (ELF/Linux → non-PIE); object / bitcode stay relocatable (PIC).
        "binary" => unit
            .link_into(compiler)
            .with_final_exe(FinalArtifact::Executable)
            .compile_hir_to_binary(&unit.hir, &out, None),
        "object" => compiler.compile_hir_to_object(&unit.hir, &out),
        "bitcode" => compiler.compile_hir_to_bitcode_file(&unit.hir, &out),
        other => {
            return Envelope::new(Verdict::Fail, format!("unknown emit `{other}`")).with_error(
                ErrorInfo::tool("E_BAD_ARGS", format!("unknown emit `{other}`")),
            )
        }
    };
    match result {
        Ok(()) => Envelope::new(Verdict::Created, format!("build {emit} OK"))
            .with_data(json!({ "artifact_path": out.display().to_string(), "emit": emit })),
        Err(errors) => codegen_fail(&errors, &unit.source),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile;

    // ── opt_level ────────────────────────────────────────────────────

    #[test]
    fn test_opt_level_missing_opt_key_defaults_to_o0() {
        assert_eq!(opt_level(&json!({})), OptLevel::O0);
    }

    #[test]
    fn test_opt_level_reads_the_requested_level() {
        assert_eq!(opt_level(&json!({"opt": 2})), OptLevel::O2);
    }

    /// Anti-regression: a value above the `u8` range must saturate
    /// through `.min(u8::MAX)` rather than truncate/wrap — a wrapped
    /// `as u8` on `256` would silently produce `0` (`OptLevel::O0`,
    /// the OPPOSITE of "maximum optimisation").
    #[test]
    fn test_opt_level_huge_value_saturates_to_o3_not_wraps_to_o0() {
        assert_eq!(
            opt_level(&json!({"opt": 999_999_999_999_u64})),
            OptLevel::O3
        );
    }

    // ── resolve_out ──────────────────────────────────────────────────
    //
    // Only the explicit-`out` branch is I/O-free (the fallback branch
    // touches the sandbox directory), so that's the branch under test.

    #[test]
    fn test_resolve_out_explicit_path_used_verbatim_regardless_of_emit() {
        for emit in ["binary", "object", "bitcode"] {
            let got =
                resolve_out(&json!({"out": "/tmp/axle_test_out"}), emit).expect("explicit out");
            assert_eq!(got, PathBuf::from("/tmp/axle_test_out"));
        }
    }

    // ── expect_fail: the argument-validation gate (no compile needed) ──

    #[test]
    fn test_expect_fail_missing_expect_key_is_a_tool_error() {
        let env = expect_fail(&json!({}));
        assert!(env.verdict == Verdict::Fail);
        assert_eq!(env.summary, "`expect` requires at least one code");
        let err = env.error.expect("missing `expect` must attach an error");
        assert_eq!(err.code, "E_BAD_ARGS");
        assert!(err.is_tool());
    }

    #[test]
    fn test_expect_fail_empty_expect_array_is_a_tool_error() {
        let env = expect_fail(&json!({"expect": []}));
        assert!(env.is_tool_error());
    }

    /// Anti-regression: `expect` entries are filtered through
    /// `Value::as_str` — a list holding only non-string JSON values
    /// (numbers, bools) must filter down to empty and hit the SAME
    /// "at least one code" gate, not silently stringify them.
    #[test]
    fn test_expect_fail_non_string_expect_entries_filter_to_empty() {
        let env = expect_fail(&json!({"expect": [42, true, null]}));
        assert!(env.is_tool_error());
        assert_eq!(env.summary, "`expect` requires at least one code");
    }

    // ── ast: the input-shape gate (no compile needed) ───────────────────

    #[test]
    fn test_ast_missing_input_is_a_tool_error() {
        let env = ast(&json!({}));
        assert!(env.verdict == Verdict::Fail);
        assert_eq!(env.summary, "input required (inline|file)");
        let err = env.error.expect("missing input must attach an error");
        assert_eq!(err.code, "E_BAD_INPUT");
        assert_eq!(err.message, "missing inline|file");
    }

    #[test]
    fn test_ast_project_only_input_is_rejected_with_a_pointer_to_axle_hir() {
        let env = ast(&json!({"project": "/some/dir"}));
        assert!(env.verdict == Verdict::Fail);
        assert_eq!(
            env.summary,
            "axle_ast: use inline|file (for a project, use axle_hir)"
        );
        let err = env.error.expect("project-only input must attach an error");
        assert_eq!(err.code, "E_BAD_INPUT");
        assert_eq!(err.message, "ast supports inline|file, not project");
    }

    // ── spy_hir: the fn/name presence gate ──────────────────────────────

    fn tiny_unit() -> Unit {
        match compile::compile_once("fn main() : void {}", "<test>.axle") {
            Ok(unit) => unit,
            Err(_) => panic!("a trivial valid program must compile"),
        }
    }

    /// A unit whose `main` declares a real local `x` — lets the
    /// both-args-present spy test reach a genuine binding instead of
    /// tripping the (unrelated) `E_NO_BINDING` tool error.
    fn unit_with_local_x() -> Unit {
        match compile::compile_once("fn main() : void { let x : i32 = 1; }", "<test>.axle") {
            Ok(unit) => unit,
            Err(_) => panic!("a trivial valid program with a local must compile"),
        }
    }

    #[test]
    fn test_spy_hir_missing_both_args_is_a_tool_error() {
        let unit = tiny_unit();
        let env = spy_hir(&unit, &json!({}));
        assert!(env.verdict == Verdict::Fail);
        assert_eq!(env.summary, "spy mode requires `fn` and `name`");
        let err = env.error.expect("missing fn/name must attach an error");
        assert_eq!(err.code, "E_BAD_ARGS");
        assert!(err.is_tool());
    }

    #[test]
    fn test_spy_hir_missing_name_only_is_still_a_tool_error() {
        let unit = tiny_unit();
        let env = spy_hir(&unit, &json!({"fn": "main"}));
        assert!(
            env.is_tool_error(),
            "a partial arg set must not pass the gate"
        );
    }

    #[test]
    fn test_spy_hir_both_args_present_clears_the_arg_gate() {
        let unit = unit_with_local_x();
        let env = spy_hir(&unit, &json!({"fn": "main", "name": "x"}));
        assert!(
            !env.is_tool_error(),
            "fn+name present, `x` a real local of `main`, must clear the arg gate \
             and resolve the binding — got a tool error instead"
        );
    }
}
