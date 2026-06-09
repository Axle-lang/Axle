//! `tower-lsp` dispatcher. Each handler is wrapped in
//! [`std::panic::AssertUnwindSafe::catch_unwind`] so that a bug in
//! one request can't poison the whole server process.
//!
//! The server keeps one [`Document`] per open URI in a `DashMap`.
//! Every `didOpen`/`didChange` runs the full analysis pipeline and
//! stashes the resulting [`AnalysisReport`] on the document so
//! request handlers can query without re-analysing.

use crate::analysis::analyze_project;
use crate::diagnostics;
use crate::document::Document;
use crate::{
    code_actions, completion, document_symbols, folding, goto, highlight, hover, inlay_hints,
    references, rename, selection, semantic_tokens, signature_help, type_nav, workspace_symbols,
};
use dashmap::DashMap;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use tower_lsp::jsonrpc::Result as LspResult;
use tower_lsp::lsp_types::{
    CodeActionOrCommand, CodeActionParams, CodeActionProviderCapability, CompletionItem,
    CompletionOptions, CompletionParams, CompletionResponse, DidChangeTextDocumentParams,
    DidCloseTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
    DocumentHighlight, DocumentHighlightParams, DocumentSymbolParams, DocumentSymbolResponse,
    FoldingRange, FoldingRangeParams, FoldingRangeProviderCapability, GotoDefinitionParams,
    GotoDefinitionResponse, Hover, HoverParams, HoverProviderCapability,
    ImplementationProviderCapability, InitializeParams, InitializeResult, InitializedParams,
    InlayHint, InlayHintParams, Location, MessageType, OneOf, PrepareRenameResponse,
    ReferenceParams, RenameOptions, RenameParams, SelectionRange, SelectionRangeParams,
    SelectionRangeProviderCapability, SemanticTokens, SemanticTokensFullOptions,
    SemanticTokensLegend, SemanticTokensOptions, SemanticTokensParams, SemanticTokensResult,
    SemanticTokensServerCapabilities, ServerCapabilities, ServerInfo, SignatureHelp,
    SignatureHelpOptions, SignatureHelpParams, SymbolInformation, TextDocumentPositionParams,
    TextDocumentSyncCapability, TextDocumentSyncKind, TextDocumentSyncOptions,
    TextDocumentSyncSaveOptions, TypeDefinitionProviderCapability, Url, WorkDoneProgressOptions,
    WorkspaceEdit, WorkspaceSymbolParams,
};
use tower_lsp::{Client, LanguageServer};
use tracing::instrument;

/// Settle window (ms) before a `didChange` triggers analysis. Keystroke
/// bursts within the window collapse to a single re-analysis.
const DEBOUNCE_MS: u64 = 150;

pub struct AxleLanguageServer {
    pub client: Client,
    pub documents: DashMap<Url, Document>,
    /// Per-URI debounce generation. Each edit bumps the counter; an
    /// analysis task that wakes to find its generation superseded drops
    /// out, so only the last edit in a burst is analysed.
    analysis_gen: DashMap<Url, u64>,
}

impl AxleLanguageServer {
    pub fn new(client: Client) -> Self {
        Self {
            client,
            documents: DashMap::new(),
            analysis_gen: DashMap::new(),
        }
    }

    /// Re-run the full pipeline for `uri` (debounced, off the async
    /// reactor), replace the document's cached report, and push
    /// diagnostics. The analysis is dropped if a newer edit superseded
    /// the snapshot it ran against, so stale diagnostics never land.
    async fn reanalyze(&self, uri: Url) {
        let generation = {
            let mut g = self.analysis_gen.entry(uri.clone()).or_insert(0);
            *g += 1;
            *g
        };
        tokio::time::sleep(std::time::Duration::from_millis(DEBOUNCE_MS)).await;
        if self.analysis_gen.get(&uri).map(|g| *g) != Some(generation) {
            return; // a newer edit arrived during the settle window
        }

        // Snapshot (text, version) together so the published diagnostics
        // are always labelled with the exact text they describe.
        let (text, version) = match self.documents.get(&uri) {
            Some(d) => (d.text(), d.version),
            None => return,
        };
        let path = uri
            .to_file_path()
            .unwrap_or_else(|_| PathBuf::from(uri.path()));

        // The pipeline (project discovery + lex + parse + sema) is
        // CPU-bound and reads sibling files from disk; run it off the
        // async reactor so concurrent requests aren't blocked. The active
        // buffer's unsaved `text` is authoritative; siblings come from disk.
        let report = match tokio::task::spawn_blocking(move || {
            let model = axle_project::discover(&path);
            analyze_project(&model, &path, &text)
        })
        .await
        {
            Ok(r) => r,
            Err(e) => {
                tracing::error!(?uri, error = %e, "analysis task failed to join");
                return;
            }
        };
        // Publish only the active file's diagnostics — errors located in
        // sibling modules belong to those files, not this one.
        let diagnostics = diagnostics::collect_for_source(&report, report.source_id);
        let new_good = report.analysis.clone();

        // Guarded write: discard the result if the document advanced past
        // the snapshot we analysed (a newer edit is already in flight).
        {
            let Some(mut d) = self.documents.get_mut(&uri) else {
                return;
            };
            if d.version != version {
                return;
            }
            if let Some(good) = new_good {
                d.last_good_analysis = Some(good);
            }
            d.report = Some(report);
        }

        self.client
            .publish_diagnostics(uri, diagnostics, Some(version))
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
                // Full-text sync, plus save notifications so a saved
                // sibling refreshes cross-file analysis for open files.
                text_document_sync: Some(TextDocumentSyncCapability::Options(
                    TextDocumentSyncOptions {
                        open_close: Some(true),
                        change: Some(TextDocumentSyncKind::FULL),
                        save: Some(TextDocumentSyncSaveOptions::Supported(true)),
                        ..Default::default()
                    },
                )),
                hover_provider: Some(HoverProviderCapability::Simple(true)),
                definition_provider: Some(OneOf::Left(true)),
                type_definition_provider: Some(TypeDefinitionProviderCapability::Simple(true)),
                implementation_provider: Some(ImplementationProviderCapability::Simple(true)),
                document_symbol_provider: Some(OneOf::Left(true)),
                completion_provider: Some(CompletionOptions {
                    resolve_provider: Some(false),
                    // `.` triggers member completion ; `:` covers
                    // `::` (scoped paths + import segments) — VS
                    // Code fires on every char in the trigger set,
                    // so both halves of `::` re-invoke us and the
                    // context detector picks up the right shape.
                    trigger_characters: Some(vec![".".into(), ":".into()]),
                    ..Default::default()
                }),
                signature_help_provider: Some(SignatureHelpOptions {
                    trigger_characters: Some(vec!["(".into(), ",".into()]),
                    retrigger_characters: None,
                    work_done_progress_options: WorkDoneProgressOptions::default(),
                }),
                references_provider: Some(OneOf::Left(true)),
                document_highlight_provider: Some(OneOf::Left(true)),
                rename_provider: Some(OneOf::Right(RenameOptions {
                    prepare_provider: Some(true),
                    work_done_progress_options: WorkDoneProgressOptions::default(),
                })),
                code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
                workspace_symbol_provider: Some(OneOf::Left(true)),
                inlay_hint_provider: Some(OneOf::Left(true)),
                folding_range_provider: Some(FoldingRangeProviderCapability::Simple(true)),
                selection_range_provider: Some(SelectionRangeProviderCapability::Simple(true)),
                semantic_tokens_provider: Some(
                    SemanticTokensServerCapabilities::SemanticTokensOptions(
                        SemanticTokensOptions {
                            legend: SemanticTokensLegend {
                                token_types: semantic_tokens::token_types(),
                                token_modifiers: Vec::new(),
                            },
                            range: Some(false),
                            full: Some(SemanticTokensFullOptions::Bool(true)),
                            work_done_progress_options: WorkDoneProgressOptions::default(),
                        },
                    ),
                ),
                ..ServerCapabilities::default()
            },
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

    #[instrument(skip_all)]
    async fn did_save(&self, _params: DidSaveTextDocumentParams) {
        // A save changes the on-disk content sibling files read, and may
        // make a new module resolvable. Refresh every open document so
        // cross-file diagnostics and resolution stay current.
        let open: Vec<Url> = self.documents.iter().map(|e| e.key().clone()).collect();
        for uri in open {
            self.reanalyze(uri).await;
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
