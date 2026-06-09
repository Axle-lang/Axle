//! `tower-lsp` dispatcher: routes each LSP request to its provider,
//! wrapped in `catch_unwind` so one bad request can't poison the server.
//! One [`Document`] per open URI in a `DashMap`; `didOpen`/`didChange`
//! re-run the (debounced) analysis pipeline and stash the report so
//! read-only handlers query without re-analysing. Capabilities live in
//! [`crate::capabilities`].

use crate::dispatch::Settle;
use crate::document::Document;
use crate::{
    code_actions, completion, document_symbols, folding, goto, highlight, hover, inlay_hints,
    references, rename, selection, semantic_tokens, signature_help, type_nav, workspace_symbols,
};
use dashmap::DashMap;
use std::panic::AssertUnwindSafe;
use tower_lsp::jsonrpc::Result as LspResult;
use tower_lsp::lsp_types::{
    CodeActionOrCommand, CodeActionParams, CompletionItem, CompletionParams, CompletionResponse,
    DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    DidSaveTextDocumentParams, DocumentHighlight, DocumentHighlightParams, DocumentSymbolParams,
    DocumentSymbolResponse, FoldingRange, FoldingRangeParams, GotoDefinitionParams,
    GotoDefinitionResponse, Hover, HoverParams, InitializeParams, InitializeResult,
    InitializedParams, InlayHint, InlayHintParams, Location, MessageType, PrepareRenameResponse,
    ReferenceParams, RenameParams, SelectionRange, SelectionRangeParams, SemanticTokens,
    SemanticTokensParams, SemanticTokensResult, ServerInfo, SignatureHelp, SignatureHelpParams,
    SymbolInformation, TextDocumentPositionParams, Url, WorkspaceEdit, WorkspaceSymbolParams,
};
use tower_lsp::{Client, LanguageServer};
use tracing::instrument;

pub struct AxleLanguageServer {
    pub client: Client,
    pub documents: DashMap<Url, Document>,
    /// Per-URI debounce generation. Each edit bumps the counter; an
    /// analysis task that wakes to find its generation superseded drops
    /// out, so only the last edit in a burst is analysed. The debounced
    /// re-analysis + panic-guard machinery lives in [`crate::dispatch`].
    pub(crate) analysis_gen: DashMap<Url, u64>,
}

impl AxleLanguageServer {
    pub fn new(client: Client) -> Self {
        Self {
            client,
            documents: DashMap::new(),
            analysis_gen: DashMap::new(),
        }
    }
}

#[tower_lsp::async_trait]
impl LanguageServer for AxleLanguageServer {
    #[instrument(skip_all)]
    async fn initialize(&self, _params: InitializeParams) -> LspResult<InitializeResult> {
        Ok(InitializeResult {
            capabilities: crate::capabilities::server_capabilities(),
            server_info: Some(ServerInfo {
                name: "axle-lsp".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
        })
    }

    async fn initialized(&self, _params: InitializedParams) {
        if crate::stdlib::stdlib_load_failed() {
            self.client
                .show_message(
                    MessageType::ERROR,
                    "axle-lsp: embedded stdlib metadata failed to load; \
                     stdlib completions and type info are unavailable.",
                )
                .await;
        }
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
        let mut doc = Document::new(&params.text_document.text, params.text_document.version);
        doc.path = uri.to_file_path().ok();
        self.documents.insert(uri.clone(), doc);
        self.reanalyze(uri, Settle::Immediate).await;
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
        self.reanalyze(uri, Settle::Debounced).await;
    }

    #[instrument(skip_all)]
    async fn did_save(&self, _params: DidSaveTextDocumentParams) {
        // A save changes the on-disk content sibling files read, and may
        // make a new module resolvable. Refresh every open document so
        // cross-file diagnostics and resolution stay current.
        let open: Vec<Url> = self.documents.iter().map(|e| e.key().clone()).collect();
        for uri in open {
            self.reanalyze(uri, Settle::Immediate).await;
        }
    }

    #[instrument(skip_all, fields(uri = %params.text_document.uri))]
    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        self.documents.remove(&params.text_document.uri);
        self.analysis_gen.remove(&params.text_document.uri);
        // Clear diagnostics so stale squiggles don't stick around.
        self.client
            .publish_diagnostics(params.text_document.uri, Vec::new(), None)
            .await;
    }

    #[instrument(skip_all)]
    async fn hover(&self, params: HoverParams) -> LspResult<Option<Hover>> {
        let uri = params
            .text_document_position_params
            .text_document
            .uri
            .clone();
        let pos = params.text_document_position_params.position;
        let out = self.with_doc(&uri, None, |doc| hover::hover_at(doc, pos));
        Ok(out)
    }

    #[instrument(skip_all)]
    async fn goto_definition(
        &self,
        params: GotoDefinitionParams,
    ) -> LspResult<Option<GotoDefinitionResponse>> {
        let uri = params
            .text_document_position_params
            .text_document
            .uri
            .clone();
        let pos = params.text_document_position_params.position;
        let out = self
            .with_doc(&uri, None, |doc| goto::definition_at(doc, &uri, pos))
            .map(GotoDefinitionResponse::Scalar);
        Ok(out)
    }

    #[instrument(skip_all)]
    async fn goto_type_definition(
        &self,
        params: GotoDefinitionParams,
    ) -> LspResult<Option<GotoDefinitionResponse>> {
        let uri = params
            .text_document_position_params
            .text_document
            .uri
            .clone();
        let pos = params.text_document_position_params.position;
        let out = self
            .with_doc(&uri, None, |doc| {
                type_nav::type_definition_at(doc, &uri, pos)
            })
            .map(GotoDefinitionResponse::Scalar);
        Ok(out)
    }

    #[instrument(skip_all)]
    async fn goto_implementation(
        &self,
        params: GotoDefinitionParams,
    ) -> LspResult<Option<GotoDefinitionResponse>> {
        let uri = params
            .text_document_position_params
            .text_document
            .uri
            .clone();
        let pos = params.text_document_position_params.position;
        let locs = self.with_doc(&uri, Vec::new(), |doc| {
            type_nav::implementation_at(doc, &uri, pos).unwrap_or_default()
        });
        if locs.is_empty() {
            return Ok(None);
        }
        Ok(Some(GotoDefinitionResponse::Array(locs)))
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
    async fn completion(&self, params: CompletionParams) -> LspResult<Option<CompletionResponse>> {
        let uri = params.text_document_position.text_document.uri.clone();
        let pos = params.text_document_position.position;
        let items: Vec<CompletionItem> =
            self.with_doc(&uri, Vec::new(), |doc| completion::items(doc, pos));
        Ok(Some(CompletionResponse::Array(items)))
    }

    #[instrument(skip_all)]
    async fn signature_help(
        &self,
        params: SignatureHelpParams,
    ) -> LspResult<Option<SignatureHelp>> {
        let uri = params
            .text_document_position_params
            .text_document
            .uri
            .clone();
        let pos = params.text_document_position_params.position;
        let out = self.with_doc(&uri, None, |doc| signature_help::signature_at(doc, pos));
        Ok(out)
    }

    #[instrument(skip_all)]
    async fn references(&self, params: ReferenceParams) -> LspResult<Option<Vec<Location>>> {
        let uri = params.text_document_position.text_document.uri.clone();
        let pos = params.text_document_position.position;
        let include_decl = params.context.include_declaration;
        let out = self.with_doc(&uri, None, |doc| {
            references::references_at(doc, &uri, pos, include_decl)
        });
        Ok(out)
    }

    #[instrument(skip_all)]
    async fn document_highlight(
        &self,
        params: DocumentHighlightParams,
    ) -> LspResult<Option<Vec<DocumentHighlight>>> {
        let uri = params
            .text_document_position_params
            .text_document
            .uri
            .clone();
        let pos = params.text_document_position_params.position;
        let out = self.with_doc(&uri, None, |doc| highlight::highlights_at(doc, pos));
        Ok(out)
    }

    #[instrument(skip_all)]
    async fn prepare_rename(
        &self,
        params: TextDocumentPositionParams,
    ) -> LspResult<Option<PrepareRenameResponse>> {
        let uri = params.text_document.uri.clone();
        let pos = params.position;
        let out = self.with_doc(&uri, None, |doc| rename::prepare(doc, pos));
        Ok(out)
    }

    #[instrument(skip_all)]
    async fn code_action(
        &self,
        params: CodeActionParams,
    ) -> LspResult<Option<Vec<CodeActionOrCommand>>> {
        let uri = params.text_document.uri.clone();
        let actions = self.with_doc(&uri, Vec::new(), |doc| code_actions::actions(doc, &params));
        if actions.is_empty() {
            return Ok(None);
        }
        Ok(Some(actions))
    }

    #[instrument(skip_all)]
    async fn symbol(
        &self,
        params: WorkspaceSymbolParams,
    ) -> LspResult<Option<Vec<SymbolInformation>>> {
        let result = match std::panic::catch_unwind(AssertUnwindSafe(|| {
            workspace_symbols::search(&self.documents, &params.query)
        })) {
            Ok(r) => r,
            Err(panic) => {
                tracing::error!(?panic, "workspace/symbol handler panicked");
                Vec::new()
            }
        };
        if result.is_empty() {
            return Ok(None);
        }
        Ok(Some(result))
    }

    #[instrument(skip_all)]
    async fn inlay_hint(&self, params: InlayHintParams) -> LspResult<Option<Vec<InlayHint>>> {
        let uri = params.text_document.uri.clone();
        let range = params.range;
        let hints = self.with_doc(&uri, Vec::new(), |doc| {
            inlay_hints::hints_in_range(doc, range)
        });
        if hints.is_empty() {
            return Ok(None);
        }
        Ok(Some(hints))
    }

    #[instrument(skip_all)]
    async fn folding_range(
        &self,
        params: FoldingRangeParams,
    ) -> LspResult<Option<Vec<FoldingRange>>> {
        let uri = params.text_document.uri.clone();
        let out = self.with_doc(&uri, Vec::new(), folding::folding_ranges);
        if out.is_empty() {
            return Ok(None);
        }
        Ok(Some(out))
    }

    #[instrument(skip_all)]
    async fn selection_range(
        &self,
        params: SelectionRangeParams,
    ) -> LspResult<Option<Vec<SelectionRange>>> {
        let uri = params.text_document.uri.clone();
        let positions = params.positions.clone();
        let out = self.with_doc(&uri, Vec::new(), |doc| {
            selection::selection_ranges(doc, &positions)
        });
        Ok(Some(out))
    }

    #[instrument(skip_all)]
    async fn semantic_tokens_full(
        &self,
        params: SemanticTokensParams,
    ) -> LspResult<Option<SemanticTokensResult>> {
        let uri = params.text_document.uri.clone();
        let toks = self.with_doc(&uri, SemanticTokens::default(), semantic_tokens::tokens);
        Ok(Some(SemanticTokensResult::Tokens(toks)))
    }

    #[instrument(skip_all)]
    async fn rename(&self, params: RenameParams) -> LspResult<Option<WorkspaceEdit>> {
        let uri = params.text_document_position.text_document.uri.clone();
        let pos = params.text_document_position.position;
        let new_name = params.new_name;
        // Rename returns a structured error instead of swallowing
        // invalid-input cases, so route it through the non-`with_doc`
        // path and propagate the Err straight to the client.
        let Some(doc) = self.documents.get(&uri) else {
            return Ok(None);
        };
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
            rename::rename(&doc, &uri, pos, &new_name)
        }));
        match result {
            Ok(r) => r,
            Err(panic) => {
                tracing::error!(?uri, ?panic, "rename handler panicked");
                Ok(None)
            }
        }
    }
}
