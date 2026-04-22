//! `tower-lsp` dispatcher. L.0 only reacts to open/change/close and
//! publishes an empty diagnostic set; later phases wire the real
//! feature modules through the same dispatcher without changing the
//! server's shape.

use crate::analysis::{analyze_once, AnalysisOutcome};
use crate::diagnostics;
use crate::document::Document;
use dashmap::DashMap;
use tower_lsp::jsonrpc::Result as LspResult;
use tower_lsp::lsp_types::{
    DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    InitializeParams, InitializeResult, InitializedParams, MessageType, ServerCapabilities,
    ServerInfo, TextDocumentSyncCapability, TextDocumentSyncKind, Url,
};
use tower_lsp::{Client, LanguageServer};

/// The single server instance. All per-file state lives in `documents`
/// (a concurrent map so request and notification tasks don't
/// serialize). `client` is the tower-lsp handle used to push
/// diagnostics and log messages back to the editor.
pub struct AxleLanguageServer {
    pub client: Client,
    pub documents: DashMap<Url, Document>,
}

impl AxleLanguageServer {
    pub fn new(client: Client) -> Self {
        Self {
            client,
            documents: DashMap::new(),
        }
    }

    /// Run `analyze_once` against the latest buffer and push a
    /// `publishDiagnostics`. L.0 always publishes an empty list —
    /// the analysis still runs so `last_good_hir` is tracked and
    /// sema crashes would surface at scaffold time rather than
    /// L.2.
    async fn reanalyze(&self, uri: Url) {
        let (text, path) = match self.documents.get(&uri) {
            Some(doc) => (doc.text(), uri.path().to_string()),
            None => return,
        };

        let (_source_id, outcome) = analyze_once(&text, &path);
        if let AnalysisOutcome::Ok(hir) = outcome {
            if let Some(mut doc) = self.documents.get_mut(&uri) {
                doc.last_good_hir = Some(hir);
            }
        }

        self.client
            .publish_diagnostics(uri, diagnostics::empty(), None)
            .await;
    }
}

#[tower_lsp::async_trait]
impl LanguageServer for AxleLanguageServer {
    async fn initialize(&self, _params: InitializeParams) -> LspResult<InitializeResult> {
        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Kind(
                    TextDocumentSyncKind::FULL,
                )),
                ..ServerCapabilities::default()
            },
            server_info: Some(ServerInfo {
                name: "axle-lsp".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
        })
    }

    async fn initialized(&self, _params: InitializedParams) {
        self.client
            .log_message(MessageType::INFO, "axle-lsp ready")
            .await;
    }

    async fn shutdown(&self) -> LspResult<()> {
        Ok(())
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let uri = params.text_document.uri.clone();
        self.documents.insert(
            uri.clone(),
            Document::new(&params.text_document.text, params.text_document.version),
        );
        self.reanalyze(uri).await;
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        let uri = params.text_document.uri.clone();
        let version = params.text_document.version;
        // L.0 assumes `TextDocumentSyncKind::FULL`: each change carries
        // the complete document text in a single content change.
        if let Some(change) = params.content_changes.into_iter().next_back() {
            if let Some(mut doc) = self.documents.get_mut(&uri) {
                doc.replace_all(&change.text, version);
            }
        }
        self.reanalyze(uri).await;
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        self.documents.remove(&params.text_document.uri);
    }
}
