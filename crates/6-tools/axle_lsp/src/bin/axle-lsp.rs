//! `axle-lsp` stdio entry point.
//!
//! Initialises tracing → stderr (never stdout, which is reserved
//! for LSP JSON-RPC) and hands the stdio pair to
//! tower-lsp.

use tower_lsp::{LspService, Server};

use axle_lsp::{logging, AxleLanguageServer};

#[tokio::main]
async fn main() {
    logging::init();
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "axle-lsp starting");

    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    let (service, socket) = LspService::new(AxleLanguageServer::new);
    Server::new(stdin, stdout, socket).serve(service).await;

    tracing::info!("axle-lsp exiting");
}
