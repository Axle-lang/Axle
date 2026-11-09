//! `tower-lsp` dispatcher: the `LanguageServer` trait impl.
//!
//! Lifecycle / notification handlers (`initialize`, `initialized`,
//! `did_*`) own the document store and the (debounced) analysis
//! lifecycle and carry their bodies here. Request handlers forward to
//! the inherent `on_*` methods in [`crate::requests`] — a trait impl
//! can't be split across files, so the bodies live there and this block
//! stays a routing table. Capabilities live in [`crate::capabilities`].

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use dashmap::DashMap;
use tower_lsp::jsonrpc::Result as LspResult;
use tower_lsp::lsp_types::request::{GotoDeclarationParams, GotoDeclarationResponse};
use tower_lsp::lsp_types::{
    CallHierarchyIncomingCall, CallHierarchyIncomingCallsParams, CallHierarchyItem,
    CallHierarchyOutgoingCall, CallHierarchyOutgoingCallsParams, CallHierarchyPrepareParams,
    CodeActionOrCommand, CodeActionParams, CodeLens, CodeLensParams, CompletionItem,
    CompletionParams, CompletionResponse, DidChangeTextDocumentParams, DidChangeWatchedFilesParams,
    DidChangeWatchedFilesRegistrationOptions, DidCloseTextDocumentParams,
    DidOpenTextDocumentParams, DidSaveTextDocumentParams, DocumentDiagnosticParams,
    DocumentDiagnosticReportResult, DocumentFormattingParams, DocumentHighlight,
    DocumentHighlightParams, DocumentLink, DocumentLinkParams, DocumentSymbolParams,
    DocumentSymbolResponse, FileSystemWatcher, FoldingRange, FoldingRangeParams, GlobPattern,
    GotoDefinitionParams, GotoDefinitionResponse, Hover, HoverParams, InitializeParams,
    InitializeResult, InitializedParams, InlayHint, InlayHintParams, Location, MessageType,
    Position, PrepareRenameResponse, Range, ReferenceParams, Registration, RenameParams,
    SelectionRange, SelectionRangeParams, SemanticTokensParams, SemanticTokensRangeParams,
    SemanticTokensRangeResult, SemanticTokensResult, ServerInfo, SignatureHelp,
    SignatureHelpParams, SymbolInformation, TextDocumentPositionParams, TextEdit,
    TypeHierarchyItem, TypeHierarchyPrepareParams, TypeHierarchySubtypesParams,
    TypeHierarchySupertypesParams, Url, WorkspaceEdit, WorkspaceSymbolParams,
};
use tower_lsp::{Client, LanguageServer};
use tracing::instrument;

use axle_fmt::FmtConfig;

use crate::dispatch::Settle;
use crate::document::Document;
use crate::{capabilities, stdlib};

pub struct AxleLanguageServer {
    pub client: Client,
    pub documents: DashMap<Url, Document>,
    /// Per-URI debounce generation. Each edit bumps the counter; an
    /// analysis task that wakes to find its generation superseded drops
    /// out, so only the last edit in a burst is analysed. The debounced
    /// re-analysis + panic-guard machinery lives in [`crate::dispatch`].
    pub(crate) analysis_gen: DashMap<Url, u64>,
    /// Whether the client advertised `completionItem.snippetSupport` at
    /// `initialize`. Gates `${…}` call snippets: a client that can't
    /// render them would otherwise show the raw tab-stop markers as
    /// literal text, so we fall back to plain inserts when it's false.
    pub(crate) snippet_support: AtomicBool,
}

impl AxleLanguageServer {
    pub fn new(client: Client) -> Self {
        Self {
            client,
            documents: DashMap::new(),
            analysis_gen: DashMap::new(),
            snippet_support: AtomicBool::new(false),
        }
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
        Ok(InitializeResult {
            capabilities: capabilities::server_capabilities(),
            server_info: Some(ServerInfo {
                name: "axle-lsp".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
        })
    }

    async fn initialized(&self, _params: InitializedParams) {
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
        // Watch `.axle` files so an edit to a sibling module outside the editor
        // refreshes cross-file analysis (see `did_change_watched_files`).
        // Registered dynamically — the static capability set has no slot. On
        // failure the feature degrades to the save-driven `did_save` push path.
        if let Ok(opts) = serde_json::to_value(DidChangeWatchedFilesRegistrationOptions {
            watchers: vec![FileSystemWatcher {
                glob_pattern: GlobPattern::String("**/*.axle".into()),
                kind: None,
            }],
        }) {
            let registration = Registration {
                id: "axle-watch-axle-files".into(),
                method: "workspace/didChangeWatchedFiles".into(),
                register_options: Some(opts),
            };
            if let Err(e) = self.client.register_capability(vec![registration]).await {
                tracing::warn!(error = %e, "axle-lsp: file-watcher registration failed");
            }
        }
        // Type hierarchy has no typed `ServerCapabilities` slot in
        // lsp-types 0.94, so advertise it by dynamic registration. The
        // handlers live in `requests`/`type_hierarchy`; on failure the
        // feature is simply absent (the client never sends the request).
        let th = Registration {
            id: "axle-type-hierarchy".into(),
            method: "textDocument/prepareTypeHierarchy".into(),
            register_options: None,
        };
        if let Err(e) = self.client.register_capability(vec![th]).await {
            tracing::warn!(error = %e, "axle-lsp: type-hierarchy registration failed");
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
    async fn did_change_watched_files(&self, _params: DidChangeWatchedFilesParams) {
        // A sibling `.axle` changed on disk outside the editor. Its
        // content feeds cross-file resolution, so refresh every open
        // document the way a save does.
        let open: Vec<Url> = self.documents.iter().map(|e| e.key().clone()).collect();
        for uri in open {
            self.reanalyze(uri, Settle::Immediate).await;
        }
    }

    // ── Requests — forward to the `on_*` bodies in `crate::requests` ──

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
        self.on_completion_resolve(item)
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
        self.on_formatting(params)
    }
}

/// Format a document into one whole-document [`TextEdit`], or `None` when
/// the buffer does not parse (the editor keeps its text), the project's `[fmt]`
/// table cannot be read (the same manifest error `axle fmt` reports), or the text
/// is already formatted. The config comes from the project that owns the file; an
/// unsaved / non-file buffer uses the defaults.
pub(crate) fn format_document(doc: &Document) -> Option<Vec<TextEdit>> {
    let source = doc.text();
    let config = fmt_config_for(doc.path.as_deref())?;
    let formatted = axle_fmt::format_source(&source, &config).ok()?;
    if formatted == source {
        return None;
    }
    let range = Range::new(Position::new(0, 0), rope_end(&doc.rope));
    Some(vec![TextEdit {
        range,
        new_text: formatted,
    }])
}

/// Resolve the formatter config for a document path from its owning
/// project — the one conversion every driver shares, so two drivers
/// cannot disagree about what "formatted" means. An unsaved / non-file
/// buffer has no project and uses the documented defaults; an unknown
/// `[fmt]` spelling is the manifest error the CLI surfaces, and here it is `None`:
/// formatting a file under the defaults would rewrite its tabs and width on every
/// save, which is the one result no driver should produce.
fn fmt_config_for(path: Option<&Path>) -> Option<FmtConfig> {
    let Some(path) = path else {
        return Some(FmtConfig::default());
    };
    axle_fmt::config_for_project(&axle_project::discover(path)).ok()
}

/// The end position of a rope: the (usually empty) line after the final
/// newline, so `(0,0)..here` spans the whole document.
fn rope_end(rope: &ropey::Rope) -> Position {
    let last = rope.len_lines().saturating_sub(1);
    Position::new(last as u32, rope.line(last).len_utf16_cu() as u32)
}

#[cfg(test)]
mod format_config_tests {
    use std::fs;

    use super::*;

    /// A `[fmt]` table the manifest reader refuses must not turn into the defaults:
    /// the file would be rewritten under a style the project did not choose.
    #[test]
    fn test_format_document_offers_no_edit_under_an_unreadable_fmt_table() {
        let dir = std::env::temp_dir().join(format!("axle_lsp_fmt_cfg_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).expect("scratch project");
        fs::write(
            dir.join("axle.toml"),
            "[package]\nname = \"p\"\nversion = \"0.1.0\"\n\n[fmt]\nuse_sort = \"sideways\"\n",
        )
        .expect("manifest");
        let source = dir.join("src").join("main.axle");
        fs::write(&source, "fn   main( ) : i32 { return 0; }\n").expect("source");
        let mut doc = Document::new("fn   main( ) : i32 { return 0; }\n", 1);
        doc.path = Some(source);
        assert!(format_document(&doc).is_none());
        // With no project to read, the defaults apply and the text is reformatted.
        let loose = Document::new("fn   main( ) : i32 { return 0; }\n", 1);
        assert!(format_document(&loose).is_some());
        let _ = fs::remove_dir_all(&dir);
    }
}
