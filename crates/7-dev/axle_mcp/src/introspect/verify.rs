//! Layer: L4 — Handlers.
//!
//! Independent IR validation. Codegen already runs `module.verify()` on
//! emit, so a successful `.ll` is verified — but this tool re-parses that
//! textual IR in a fresh LLVM context and verifies it again, which also
//! catches the class of bug where the IR does not round-trip through the
//! textual form (the opaque "invalid record" a real build can hide).
//!
//! Entry: `render(unit, opt)`.

use inkwell::context::Context;
use inkwell::memory_buffer::MemoryBuffer;
use serde_json::json;

use axle_codegen::OptLevel;

use crate::compile::{codegen_fail, Unit};
use crate::envelope::{Envelope, Verdict};
use crate::error_model::ErrorInfo;

/// Emit the IR, re-parse it in a fresh context, and run `module.verify()`.
pub fn render(unit: &Unit, opt: OptLevel) -> Envelope {
    let ir = match unit
        .compiler("mcp_verify", opt)
        .compile_hir_to_ir_str(&unit.hir)
    {
        Ok(ir) => ir,
        Err(errors) => return codegen_fail(&errors, &unit.source),
    };

    // inkwell's memory-buffer constructors treat the last byte as a nul
    // one-past-the-end, so the input must carry a trailing nul.
    let mut bytes = ir.into_bytes();
    bytes.push(0);
    let context = Context::create();
    let buffer = MemoryBuffer::create_from_memory_range_copy(&bytes, "mcp_verify");
    let module = match context.create_module_from_ir(buffer) {
        Ok(m) => m,
        Err(e) => {
            return Envelope::new(Verdict::Fail, "emitted IR does not re-parse".to_string())
                .with_data(json!({ "violations": [e.to_string()] }))
                .with_error(ErrorInfo::domain(
                    "IR_PARSE",
                    "textual IR round-trip failed",
                ))
        }
    };

    match module.verify() {
        Ok(()) => Envelope::pass("module.verify() OK — IR is valid"),
        Err(e) => {
            let violations: Vec<String> = e.to_string().lines().map(str::to_string).collect();
            Envelope::new(Verdict::Fail, "module.verify() failed".to_string())
                .with_data(json!({ "violations": violations }))
                .with_error(ErrorInfo::domain(
                    "IR_INVALID",
                    "LLVM module verification failed",
                ))
        }
    }
}
