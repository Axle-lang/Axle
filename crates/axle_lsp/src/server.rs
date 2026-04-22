//! `tower-lsp` dispatcher. Each handler is wrapped in
//! [`std::panic::AssertUnwindSafe::catch_unwind`] so that a bug in
//! one request can't poison the whole server process.
//!
//! The server keeps one [`Document`] per open URI in a `DashMap`.
//! Every `didOpen`/`didChange` runs the full analysis pipeline and
//! stashes the resulting [`AnalysisReport`] on the document so
//! request handlers can query without re-analysing.

use crate::analysis::analyze_once;
use crate::diagnostics;
use crate::document::Document;
use crate::{completion, document_symbols, goto, hover};
use dashmap::DashMap;
use std::panic::AssertUnwindSafe;
use tower_lsp::jsonrpc::Result as LspResult;
use tower_lsp::lsp_types::{
    CompletionItem, CompletionOptions, CompletionParams, CompletionResponse,
    DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    DocumentSymbolParams, DocumentSymbolResponse, GotoDefinitionParams, GotoDefinitionResponse,
    Hover, HoverParams, HoverProviderCapability, InitializeParams, InitializeResult,
    InitializedParams, MessageType, OneOf, ServerCapabilities, ServerInfo,
    TextDocumentSyncCapability, TextDocumentSyncKind, Url,
};
use tower_lsp::{Client, LanguageServer};
use tracing::instrument;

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

    /// Re-run the full pipeline for `uri`, replace the document's
    /// cached report, and push the resulting diagnostics.
    async fn reanalyze(&self, uri: Url) {
        let (text, path) = match self.documents.get(&uri) {
            Some(d) => (d.text(), uri.path().to_string()),
            None => return,
        };

        let report = analyze_once(&text, &path);
        let diagnostics = diagnostics::collect(&report);
        let version = self.documents.get(&uri).map(|d| d.version);

        if let Some(mut d) = self.documents.get_mut(&uri) {
            d.report = Some(report);
        }

        self.client
            .publish_diagnostics(uri, diagnostics, version)
            .await;
    }

    /// Run `f` against the cached document, trapping panics. Returns
    /// the fallback value if the document is unknown or `f` panics.
    fn with_doc<R>(&self, uri: &Url, fallback: R, f: impl FnOnce(&Document) -> R) -> R {
        let Some(doc) = self.documents.get(uri) else {
            return fallback;
        };
        match std::panic::catch_unwind(AssertUnwindSafe(|| f(&doc))) {
            Ok(v) => v,
            Err(panic) => {
                tracing::error!(?uri, ?panic, "handler panicked");
                fallback
            }
        }
    }
}

#[tower_lsp::async_trait]
impl LanguageServer for AxleLanguageServer {
    #[instrument(skip_all)]
    async fn initialize(&self, _params: InitializeParams) -> LspResult<InitializeResult> {
        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Kind(
                    TextDocumentSyncKind::FULL,
                )),
                hover_provider: Some(HoverProviderCapability::Simple(true)),
                definition_provider: Some(OneOf::Left(true)),
                document_symbol_provider: Some(OneOf::Left(true)),
                completion_provider: Some(CompletionOptions {
                    resolve_provider: Some(false),
                    trigger_characters: Some(vec![".".into(), ":".into()]),
                    ..Default::default()
                }),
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

    #[instrument(skip_all, fields(uri = %params.text_document.uri))]
    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let uri = params.text_document.uri.clone();
        self.documents.insert(
            uri.clone(),
            Document::new(&params.text_document.text, params.text_document.version),
        );
        self.reanalyze(uri).await;
    }

    #[instrument(skip_all, fields(uri = %params.text_document.uri))]
    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        let uri = params.text_document.uri.clone();
        let version = params.text_document.version;
        if let Some(change) = params.content_changes.into_iter().next_back() {
            if let Some(mut d) = self.documents.get_mut(&uri) {
                d.replace_all(&change.text, version);
            }
        }
        self.reanalyze(uri).await;
    }

    #[instrument(skip_all, fields(uri = %params.text_document.uri))]
    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        self.documents.remove(&params.text_document.uri);
        // Clear diagnostics so stale squiggles don't stick around.
        self.client
            .publish_diagnostics(params.text_document.uri, Vec::new(), None)
            .await;
    }

    #[instrument(skip_all)]
    async fn hover(&self, params: HoverParams) -> LspResult<Option<Hover>> {
        let uri = params.text_document_position_params.text_document.uri.clone();
        let pos = params.text_document_position_params.position;
        let out = self.with_doc(&uri, None, |doc| hover::hover_at(doc, pos));
        Ok(out)
    }

    #[instrument(skip_all)]
    async fn goto_definition(
        &self,
        params: GotoDefinitionParams,
    ) -> LspResult<Option<GotoDefinitionResponse>> {
        let uri = params.text_document_position_params.text_document.uri.clone();
        let pos = params.text_document_position_params.position;
        let out = self
            .with_doc(&uri, None, |doc| goto::definition_at(doc, &uri, pos))
            .map(GotoDefinitionResponse::Scalar);
        Ok(out)
    }

    #[instrument(skip_all)]
    async fn document_symbol(
        &self,
        params: DocumentSymbolParams,
    ) -> LspResult<Option<DocumentSymbolResponse>> {
        let uri = params.text_document.uri.clone();
        let symbols = self.with_doc(&uri, Vec::new(), document_symbols::symbols);
        if symbols.is_empty() {
            return Ok(None);
        }
        Ok(Some(DocumentSymbolResponse::Nested(symbols)))
    }

    #[instrument(skip_all)]
    async fn completion(
        &self,
        params: CompletionParams,
    ) -> LspResult<Option<CompletionResponse>> {
        let uri = params.text_document_position.text_document.uri.clone();
        let items: Vec<CompletionItem> = self.with_doc(&uri, Vec::new(), completion::items);
        Ok(Some(CompletionResponse::Array(items)))
    }
}

