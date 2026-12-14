//! Layer: L4 — Handlers — user entry points.
//! Depends on: axle_diagnostics (L0), axle_lexer (L2), axle_parser (L2), axle_ast (L1), axle_sema (L2), axle_sema_decisions (L2), axle_hir (L1), axle_hir_exports (L1), axle_hir_core (L0), axle_codegen (L3), axle_codegen_lowering (L3), axle_project (L3), axle_fmt (L3), axle_common (L0), axle_stdlib (L3), axle_stdlib_drift (L4), axle_runtime (L3).
//!
//!
//! `axle_mcp` — an MCP (Model Context Protocol) server that fronts the
//! Axle compiler as a **library**, so an AI agent can build and inspect
//! Axle code (inline / file / project) through verdict-first, token-thin
//! tools instead of shelling out and re-reading whole dumps.
//!
//! Pipeline role: an L4 driver (like `axle_cli` / `axle_lsp`). It calls
//! down into `axle_lexer` → `axle_parser` → `axle_sema` → `axle_codegen`
//! and distils each result — the `.ll`, the HIR, the sema facts, the
//! diagnostics — into filtered JSON. It decides nothing about the
//! language; it observes what the lower layers produced.
//!
//! Entry/exit invariants: every tool returns an [`envelope::Envelope`]
//! (verdict + summary + optional bounded data). Failures carry a
//! three-class error (`TOOLCHAIN` / `DOMAIN` / `TOOL`) so an agent never
//! confuses a broken environment with wrong code. All execution is
//! bounded and confined to `./tmp/axle-mcp`.

mod compile;
mod envelope;
mod error_model;
mod exec;
mod introspect;
mod opt_arg;
mod protocol;
mod sandbox;
mod tools;

use std::io;

use serde_json::Value;

/// Run the MCP server over stdio until the client closes the connection.
///
/// # Errors
/// Propagates a fatal stdio I/O error from the read/write loop.
pub fn serve() -> io::Result<()> {
    protocol::serve()
}

/// Invoke one tool by name and return its response envelope as JSON. The
/// in-process entry the integration tests drive (the stdio transport is
/// exercised separately).
pub fn call_tool(name: &str, args: &Value) -> Value {
    serde_json::to_value(tools::call(name, args)).unwrap_or(Value::Null)
}

/// The `tools/list` catalogue as JSON (tool names + input schemas).
pub fn list_tools() -> Value {
    tools::list_json()
}
