//! `tower-lsp` dispatcher: the `LanguageServer` trait impl.
//!
//! Lifecycle / notification handlers (`initialize`, `initialized`,
//! `did_*`) own the document store and carry their bodies here; each
//! files what must be analysed with [`super::reanalysis`] and returns, so no
//! notification holds up a request. Request handlers forward to
//! the inherent `on_*` methods in [`super::requests`] — a trait impl
//! can't be split across files, so the bodies live there and this block
//! stays a routing table. Capabilities live in [`super::capabilities`].

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Once};

use dashmap::DashMap;
use serde_json::json;
use tokio::task;
use tower_lsp::jsonrpc::Result as LspResult;
use tower_lsp::lsp_types::request::{GotoDeclarationParams, GotoDeclarationResponse};
use tower_lsp::lsp_types::{
    CallHierarchyIncomingCall, CallHierarchyIncomingCallsParams, CallHierarchyItem,
    CallHierarchyOutgoingCall, CallHierarchyOutgoingCallsParams, CallHierarchyPrepareParams,
    CodeActionOrCommand, CodeActionParams, CodeLens, CodeLensParams, CompletionItem,
    CompletionParams, CompletionResponse, DidChangeTextDocumentParams, DidChangeWatchedFilesParams,
    DidCloseTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
    DocumentDiagnosticParams, DocumentDiagnosticReportResult, DocumentFormattingParams,
    DocumentHighlight, DocumentHighlightParams, DocumentLink, DocumentLinkParams,
    DocumentRangeFormattingParams, DocumentSymbolParams, DocumentSymbolResponse, FoldingRange,
    FoldingRangeParams, GotoDefinitionParams, GotoDefinitionResponse, Hover, HoverParams,
    InitializeParams, InitializeResult, InitializedParams, InlayHint, InlayHintParams, Location,
    MessageType, PrepareRenameResponse, ReferenceParams, Registration, RenameParams,
    SelectionRange, SelectionRangeParams, SemanticTokensParams, SemanticTokensRangeParams,
    SemanticTokensRangeResult, SemanticTokensResult, ServerInfo, SignatureHelp,
    SignatureHelpParams, SymbolInformation, TextDocumentPositionParams, TextEdit,
    TypeHierarchyItem, TypeHierarchyPrepareParams, TypeHierarchySubtypesParams,
    TypeHierarchySupertypesParams, Url, WorkspaceEdit, WorkspaceSymbolParams,
};
use tower_lsp::{Client, LanguageServer};
use tracing::instrument;

use super::capabilities;
use super::dispatch::trapped;
use super::reanalysis::Reanalysis;
use crate::session::document::Document;
use crate::session::stdlib;

pub struct AxleLanguageServer {
    pub client: Client,
    pub documents: Arc<DashMap<Url, Document>>,
    /// Keeps the analyses of `documents` current.
    pub(super) reanalysis: Arc<Reanalysis>,
    /// The workers of `reanalysis` start with the session, once.
    workers_started: Once,
    /// Whether the client advertised `completionItem.snippetSupport` at
    /// `initialize`. Gates `${…}` call snippets: a client that can't
    /// render them would otherwise show the raw tab-stop markers as
    /// literal text, so we fall back to plain inserts when it's false.
    pub(crate) snippet_support: AtomicBool,
}

impl AxleLanguageServer {
    pub fn new(client: Client) -> Self {
        let documents = Arc::new(DashMap::new());
        Self {
            reanalysis: Arc::new(Reanalysis::new(Arc::clone(&documents), client.clone())),
            workers_started: Once::new(),
            client,
            documents,
            snippet_support: AtomicBool::new(false),
        }
    }

    /// Ask the client for one more capability. Refused, the feature is absent and
    /// the rest of the server works.
    async fn register(&self, registration: Registration) {
        let method = registration.method.clone();
        if let Err(error) = self.client.register_capability(vec![registration]).await {
            tracing::warn!(%error, method, "the client refused a registration");
        }
    }
}

/// Tell the server when a module changes on disk outside the editor.
fn axle_file_watcher() -> Registration {
    Registration {
        id: "axle-watch-axle-files".into(),
        method: "workspace/didChangeWatchedFiles".into(),
        register_options: Some(json!({ "watchers": [{ "globPattern": "**/*.axle" }] })),
    }
}

#[tower_lsp::async_trait]
impl LanguageServer for AxleLanguageServer {
    // ── Lifecycle / notifications (own the document + analysis state) ──

    #[instrument(skip_all)]
    async fn initialize(&self, params: InitializeParams) -> LspResult<InitializeResult> {
        // Record whether the client can render `${…}` snippets. We only
        // emit call snippets when it can; otherwise a non-snippet client
        // would display the literal tab-stop markers in the buffer.
        let snippets = params
            .capabilities
            .text_document
            .as_ref()
            .and_then(|td| td.completion.as_ref())
            .and_then(|c| c.completion_item.as_ref())
            .and_then(|ci| ci.snippet_support)
            .unwrap_or(false);
        self.snippet_support.store(snippets, Ordering::Relaxed);
        self.reanalysis.refresh().record(&params.capabilities);
        Ok(InitializeResult {
            capabilities: capabilities::server_capabilities(),
            server_info: Some(ServerInfo {
                name: "axle-lsp".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
        })
    }

    async fn initialized(&self, _params: InitializedParams) {
        self.workers_started.call_once(|| self.reanalysis.start());
        if stdlib::stdlib_load_failed() {
            self.client
                .show_message(
                    MessageType::ERROR,
                    "axle-lsp: embedded stdlib metadata failed to load; \
                     stdlib completions and type info are unavailable.",
                )
                .await;
        }
        if let Some(warning) = stdlib::stale_stdlib_warning() {
            self.client
                .show_message(MessageType::WARNING, warning)
                .await;
        }
        self.register(axle_file_watcher()).await;
        // Type hierarchy has no slot in the static capabilities of lsp-types.
        self.register(Registration {
            id: "axle-type-hierarchy".into(),
            method: "textDocument/prepareTypeHierarchy".into(),
            register_options: None,
        })
        .await;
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
        let built = trapped(|| {
            let mut doc = Document::new(&params.text_document.text, params.text_document.version);
            doc.path = uri.to_file_path().ok();
            doc
        });
        match built {
            Ok(doc) => {
                self.documents.insert(uri.clone(), doc);
                self.reanalysis.opened(uri);
            }
            Err(reason) => tracing::error!(?uri, %reason, "opening the document panicked"),
        }
    }

    #[instrument(skip_all, fields(uri = %params.text_document.uri))]
    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        let uri = params.text_document.uri.clone();
        let version = params.text_document.version;
        if let Some(change) = params.content_changes.into_iter().next_back() {
            if let Some(mut d) = self.documents.get_mut(&uri) {
                if let Err(reason) = trapped(|| d.replace_all(&change.text, version)) {
                    tracing::error!(?uri, %reason, "applying the edit panicked");
                    return;
                }
            }
        }
        self.reanalysis.edited(uri);
    }

    #[instrument(skip_all)]
    async fn did_save(&self, params: DidSaveTextDocumentParams) {
        // A save changes the on-disk content sibling files read, and may
        // make a new module resolvable.
        self.reanalysis.disk_changed(Some(params.text_document.uri));
    }

    #[instrument(skip_all, fields(uri = %params.text_document.uri))]
    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        let closed = self.documents.remove(&params.text_document.uri);
        self.reanalysis.closed(&params.text_document.uri);
        // Freeing the program of the last document that read it is long.
        task::spawn_blocking(move || drop(closed));
        // Clear diagnostics so stale squiggles don't stick around.
        self.client
            .publish_diagnostics(params.text_document.uri, Vec::new(), None)
            .await;
    }

    #[instrument(skip_all)]
    async fn did_change_watched_files(&self, _params: DidChangeWatchedFilesParams) {
        // A sibling `.axle` changed on disk outside the editor; refresh
        // every open document the way a save does.
        self.reanalysis.disk_changed(None);
    }

    // ── Requests — forward to the `on_*` bodies in `super::requests` ──

    async fn goto_declaration(
        &self,
        params: GotoDeclarationParams,
    ) -> LspResult<Option<GotoDeclarationResponse>> {
        self.on_goto_declaration(params)
    }

    async fn goto_definition(
        &self,
        params: GotoDefinitionParams,
    ) -> LspResult<Option<GotoDefinitionResponse>> {
        self.on_goto_definition(params)
    }

    async fn goto_type_definition(
        &self,
        params: GotoDefinitionParams,
    ) -> LspResult<Option<GotoDefinitionResponse>> {
        self.on_goto_type_definition(params)
    }

    async fn goto_implementation(
        &self,
        params: GotoDefinitionParams,
    ) -> LspResult<Option<GotoDefinitionResponse>> {
        self.on_goto_implementation(params)
    }

    async fn references(&self, params: ReferenceParams) -> LspResult<Option<Vec<Location>>> {
        self.on_references(params)
    }

    async fn prepare_call_hierarchy(
        &self,
        params: CallHierarchyPrepareParams,
    ) -> LspResult<Option<Vec<CallHierarchyItem>>> {
        self.on_prepare_call_hierarchy(params)
    }

    async fn incoming_calls(
        &self,
        params: CallHierarchyIncomingCallsParams,
    ) -> LspResult<Option<Vec<CallHierarchyIncomingCall>>> {
        self.on_incoming_calls(params)
    }

    async fn outgoing_calls(
        &self,
        params: CallHierarchyOutgoingCallsParams,
    ) -> LspResult<Option<Vec<CallHierarchyOutgoingCall>>> {
        self.on_outgoing_calls(params)
    }

    async fn prepare_type_hierarchy(
        &self,
        params: TypeHierarchyPrepareParams,
    ) -> LspResult<Option<Vec<TypeHierarchyItem>>> {
        self.on_prepare_type_hierarchy(params)
    }

    async fn supertypes(
        &self,
        params: TypeHierarchySupertypesParams,
    ) -> LspResult<Option<Vec<TypeHierarchyItem>>> {
        self.on_type_hierarchy_supertypes(params)
    }

    async fn subtypes(
        &self,
        params: TypeHierarchySubtypesParams,
    ) -> LspResult<Option<Vec<TypeHierarchyItem>>> {
        self.on_type_hierarchy_subtypes(params)
    }

    async fn code_lens(&self, params: CodeLensParams) -> LspResult<Option<Vec<CodeLens>>> {
        self.on_code_lens(params)
    }

    async fn document_link(
        &self,
        params: DocumentLinkParams,
    ) -> LspResult<Option<Vec<DocumentLink>>> {
        self.on_document_link(params)
    }

    async fn code_lens_resolve(&self, lens: CodeLens) -> LspResult<CodeLens> {
        self.on_code_lens_resolve(lens)
    }

    async fn document_highlight(
        &self,
        params: DocumentHighlightParams,
    ) -> LspResult<Option<Vec<DocumentHighlight>>> {
        self.on_document_highlight(params)
    }

    async fn hover(&self, params: HoverParams) -> LspResult<Option<Hover>> {
        self.on_hover(params)
    }

    async fn folding_range(
        &self,
        params: FoldingRangeParams,
    ) -> LspResult<Option<Vec<FoldingRange>>> {
        self.on_folding_range(params)
    }

    async fn selection_range(
        &self,
        params: SelectionRangeParams,
    ) -> LspResult<Option<Vec<SelectionRange>>> {
        self.on_selection_range(params)
    }

    async fn document_symbol(
        &self,
        params: DocumentSymbolParams,
    ) -> LspResult<Option<DocumentSymbolResponse>> {
        self.on_document_symbol(params)
    }

    async fn semantic_tokens_full(
        &self,
        params: SemanticTokensParams,
    ) -> LspResult<Option<SemanticTokensResult>> {
        self.on_semantic_tokens_full(params)
    }

    async fn semantic_tokens_range(
        &self,
        params: SemanticTokensRangeParams,
    ) -> LspResult<Option<SemanticTokensRangeResult>> {
        self.on_semantic_tokens_range(params)
    }

    async fn inlay_hint(&self, params: InlayHintParams) -> LspResult<Option<Vec<InlayHint>>> {
        self.on_inlay_hint(params)
    }

    async fn completion(&self, params: CompletionParams) -> LspResult<Option<CompletionResponse>> {
        self.on_completion(params)
    }

    async fn completion_resolve(&self, item: CompletionItem) -> LspResult<CompletionItem> {
        Self::on_completion_resolve(item)
    }

    async fn diagnostic(
        &self,
        params: DocumentDiagnosticParams,
    ) -> LspResult<DocumentDiagnosticReportResult> {
        self.on_diagnostic(params)
    }

    async fn signature_help(
        &self,
        params: SignatureHelpParams,
    ) -> LspResult<Option<SignatureHelp>> {
        self.on_signature_help(params)
    }

    async fn code_action(
        &self,
        params: CodeActionParams,
    ) -> LspResult<Option<Vec<CodeActionOrCommand>>> {
        self.on_code_action(params)
    }

    async fn rename(&self, params: RenameParams) -> LspResult<Option<WorkspaceEdit>> {
        self.on_rename(params)
    }

    async fn prepare_rename(
        &self,
        params: TextDocumentPositionParams,
    ) -> LspResult<Option<PrepareRenameResponse>> {
        self.on_prepare_rename(params)
    }

    async fn symbol(
        &self,
        params: WorkspaceSymbolParams,
    ) -> LspResult<Option<Vec<SymbolInformation>>> {
        self.on_symbol(params)
    }

    async fn formatting(
        &self,
        params: DocumentFormattingParams,
    ) -> LspResult<Option<Vec<TextEdit>>> {
        self.on_formatting(params).await
    }

    async fn range_formatting(
        &self,
        params: DocumentRangeFormattingParams,
    ) -> LspResult<Option<Vec<TextEdit>>> {
        self.on_range_formatting(params).await
    }
}
