//! Layer: L4 — Handlers.
//!
//! The MCP transport: newline-delimited JSON-RPC 2.0 over stdio (the MCP
//! stdio transport). One request per line in, one response per line out,
//! logs to stderr only. Handles `initialize`, `tools/list`, `tools/call`,
//! `ping`, and the `initialized` notification. Hand-rolled — no SDK — so
//! the server stays dependency-light and stable to redistribute.
//!
//! Entry: `serve` runs the blocking read/dispatch/write loop.

use std::io::{BufRead, Write};

use serde_json::{json, Value};

use crate::tools;

/// The MCP protocol revision advertised when the client sends none.
const DEFAULT_PROTOCOL: &str = "2024-11-05";

/// Run the stdio JSON-RPC loop until stdin closes.
pub fn serve() -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    eprintln!(
        "axle-mcp {} ready on stdio ({} tools)",
        env!("CARGO_PKG_VERSION"),
        tool_count()
    );
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = handle_line(&line) {
            serde_json::to_writer(&mut out, &response)?;
            out.write_all(b"\n")?;
            out.flush()?;
        }
    }
    Ok(())
}

fn tool_count() -> usize {
    tools::list_json().as_array().map_or(0, Vec::len)
}

fn result_response(id: Option<Value>, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id.unwrap_or(Value::Null), "result": result })
}

fn error_response(id: Option<Value>, code: i64, message: String) -> Value {
    json!({ "jsonrpc": "2.0", "id": id.unwrap_or(Value::Null), "error": { "code": code, "message": message } })
}

/// Parse one JSON-RPC message and produce its response, or `None` for a
/// notification (no `id`) that expects no reply.
fn handle_line(line: &str) -> Option<Value> {
    let request: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => return Some(error_response(None, -32700, format!("parse error: {e}"))),
    };
    let id = request.get("id").cloned();
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    let params = request.get("params").cloned().unwrap_or(Value::Null);

    match method {
        "initialize" => Some(result_response(id, initialize_result(&params))),
        "notifications/initialized" | "initialized" => None,
        "ping" => Some(result_response(id, json!({}))),
        "tools/list" => Some(result_response(id, json!({ "tools": tools::list_json() }))),
        "tools/call" => Some(handle_tools_call(id, &params)),
        // Unknown notification (no id): silently ignore, per JSON-RPC.
        _ if id.is_none() => None,
        _ => Some(error_response(
            id,
            -32601,
            format!("method not found: {method}"),
        )),
    }
}

fn initialize_result(params: &Value) -> Value {
    let version = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_PROTOCOL);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {} },
        "serverInfo": { "name": "axle-mcp", "version": env!("CARGO_PKG_VERSION") },
    })
}

/// Run a tool and wrap its envelope as an MCP `tools/call` result. Only a
/// `TOOL`-class failure sets `isError` — a rejected program is a clean
/// tool run with a `fail` verdict, not a transport error.
fn handle_tools_call(id: Option<Value>, params: &Value) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let envelope = tools::call(name, &args);
    let is_error = envelope.is_tool_error();
    let text = serde_json::to_string(&envelope).unwrap_or_else(|_| {
        json!({ "verdict": "broken", "summary": "envelope serialization failed" }).to_string()
    });
    result_response(
        id,
        json!({
            "content": [ { "type": "text", "text": text } ],
            "isError": is_error,
        }),
    )
}
