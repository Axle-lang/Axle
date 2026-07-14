//! Layer: L4 — Handlers.
//!
//! The compile / introspect / run tool bodies. Each resolves the request
//! into an analysed [`crate::compile::Unit`] and then answers: `check`
//! stops at sema; `build` emits an artefact; `run` executes it bounded;
//! `hir` / `llvm` / `facts` return a filtered view.
//!
//! Entry: called by the dispatcher in [`super`].

use crate::compile::{codegen_fail, compile_input, make_compiler, parse_only};
use crate::envelope::{Envelope, Verdict};
use crate::error_model::ErrorInfo;
use crate::introspect::Budget;
use crate::{exec, introspect, sandbox};
use axle_codegen::OptLevel;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static BUILD_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Codegen optimisation level from the request's `opt` (0..3), default 0.
fn opt_level(args: &Value) -> OptLevel {
    let level = args.get("opt").and_then(Value::as_u64).unwrap_or(0);
    OptLevel::from_u8(level.min(u64::from(u8::MAX)) as u8)
}

/// `axle_check` — sema only, the cheapest feedback loop.
pub fn check(args: &Value) -> Envelope {
    match compile_input(args) {
        Ok(unit) => Envelope::pass(format!(
            "compile OK — {} function(s)",
            unit.hir.functions.len()
        )),
        Err(fail) => fail.into_envelope(),
    }
}

/// `axle_hir` — a filtered HIR view (summary | fn:<name> | full).
pub fn hir(args: &Value) -> Envelope {
    let unit = match compile_input(args) {
        Ok(u) => u,
        Err(fail) => return fail.into_envelope(),
    };
    let mode = args
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("summary");
    if mode == "spy" {
        return spy_hir(&unit, args);
    }
    introspect::hir::render(&unit, mode, &Budget::from_args(args))
}

/// `axle_hir { mode: "spy" }` — resolve the `fn` + `name` args and track
/// read/write sites of that binding. Missing args are a TOOL-class error.
fn spy_hir(unit: &crate::compile::Unit, args: &Value) -> Envelope {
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
        match std::fs::read_to_string(f) {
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
    let strict = args.get("strict").and_then(Value::as_bool).unwrap_or(false);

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
    std::fs::create_dir_all(&dir).map_err(|e| format!("{e}"))?;
    let ext = match emit {
        "object" => ".o",
        "bitcode" => ".bc",
        _ => std::env::consts::EXE_SUFFIX,
    };
    let nonce = BUILD_COUNTER.fetch_add(1, Ordering::Relaxed);
    Ok(dir.join(format!(
        "axle_build_{}_{}{}",
        std::process::id(),
        nonce,
        ext
    )))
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
        "binary" => compiler
            .with_final_exe(true)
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
