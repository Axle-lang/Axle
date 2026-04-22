//! `axle-lsp` binary — a stdio JSON-RPC loop hosting
//! [`axle_lsp::AxleLanguageServer`].
//!
//! Editors launch this binary and speak LSP on stdin/stdout. No
//! CLI flags yet; L.1 may add `--log-file` for debugging.

use axle_lsp::AxleLanguageServer;
use tower_lsp::{LspService, Server};

#[tokio::main]
async fn main() {
    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    let (service, socket) = LspService::new(AxleLanguageServer::new);
    Server::new(stdin, stdout, socket).serve(service).await;
}
