//! Layer: L4 — Handlers.
//!
//! Binary entry for the Axle MCP server. Starts the stdio JSON-RPC loop;
//! a fatal I/O error exits non-zero so a supervising client notices.

fn main() {
    if let Err(e) = axle_mcp::serve() {
        eprintln!("axle-mcp: fatal I/O error: {e}");
        std::process::exit(1);
    }
}
