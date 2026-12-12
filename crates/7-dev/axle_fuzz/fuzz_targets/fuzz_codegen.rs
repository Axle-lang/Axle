//! Fuzz target for the full pipeline through codegen.
//!
//! Contract: for any utf8 input that lexes + parses + sema-passes
//! cleanly, codegen must produce a verifying LLVM module — no
//! panic, no refusal, no `module.verify()` failure, no `Unsupported` leak.
//!
//! Most inputs die at parse or sema; the interesting bugs are
//! *sema-clean but codegen-buggy* HIR shapes — codegen's
//! `internal_err(*_LEAKED_PAST_SEMA)` markers are designed to be
//! unreachable in production, so a single one popping up under
//! the fuzzer indicates a missing sema check.

#![no_main]

use std::str;
use std::sync::Once;

use libfuzzer_sys::fuzz_target;

use axle_common::target::Target;
use axle_parser::Parser;

use axle_sema::AnalyzeOptions;

use axle_codegen_llvm_kernel::ir::Context;
use axle_codegen_lowering::{CodegenOptions, ProgramLowering};

#[path = "common.rs"]
mod common;

/// LLVM target backends register once per process; subsequent
/// fuzz iterations reuse the registration.
fn ensure_llvm_ready() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        axle_codegen::ensure_backends_for(Target::host().triple());
    });
}

// An LLVM `Context` is `!Sync`, so a thread-local cell is the right shape
// (`fuzz_target!` runs single-threaded). Reusing one across iterations avoids
// monotonic RSS growth from LLVM's type-interning arenas — a fresh context
// per iteration leaks over a long fuzz session.
thread_local! {
    static LLVM_CONTEXT: Context = Context::new();
}

fuzz_target!(|data: &[u8]| {
    let Ok(src) = str::from_utf8(data) else {
        return;
    };
    let Ok(tokens) = axle_lexer::tokenize(src) else {
        return;
    };
    let Ok(program) = Parser::new(tokens).parse_program() else {
        return;
    };
    let meta = common::merged_stdlib_metadata();
    let opts = AnalyzeOptions::with_stdlib(meta);
    let Ok(hir) = axle_sema::analyze_with_opts(&program, opts) else {
        return;
    };

    // Sema-clean HIR — now exercise codegen. A panic or a
    // `verify()` failure here is the fuzz signal.
    ensure_llvm_ready();
    LLVM_CONTEXT.with(|context| {
        // A sema-clean program codegen refuses is a missing sema check: `axle check`
        // accepted it and the build reports an internal error.
        let lowering = ProgramLowering {
            hir: &hir,
            module_name: "fuzz",
            metadata: meta,
            options: CodegenOptions::default(),
        };
        let module = match lowering.lower(context) {
            Ok(module) => module,
            Err(error) => panic!("codegen refused a sema-clean program: {error:?}"),
        };
        // A sema-clean HIR that emits LLVM IR but fails
        // `verify()` is a backend bug. Asserting here lets
        // cargo-fuzz capture the input as a reproducer.
        if let Err(e) = module.verify() {
            panic!(
                "module.verify() rejected codegen output:\n{}\nIR:\n{}",
                e,
                module.ir_text(),
            );
        }
    });
});
