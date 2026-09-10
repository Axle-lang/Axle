//! Tracing subscriber config. Logs go to stderr — stdout is
//! exclusively for LSP JSON-RPC.
//!
//! Respects `RUST_LOG` when present so local dev can crank up
//! verbosity without rebuilding; falls back to `axle_lsp=info`.

use std::io;

use tracing_subscriber::{fmt, prelude::*, EnvFilter};

/// Install the global subscriber. Safe to call exactly once at
/// process start. Using the `try_init` variant makes redundant calls
/// from test binaries a no-op instead of a panic.
pub fn init() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("axle_lsp=info,axle_sema=warn,axle_parser=warn"));
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(
            fmt::layer()
                .with_writer(io::stderr)
                .with_target(false)
                .without_time(),
        )
        .try_init();
}
