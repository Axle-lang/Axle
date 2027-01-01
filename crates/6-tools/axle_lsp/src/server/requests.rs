//! Request-handler bodies for [`AxleLanguageServer`].
//!
//! The `LanguageServer` trait impl in [`super::AxleLanguageServer`] must be a single
//! block, so the per-request logic lives here as inherent `on_*` methods
//! the trait methods forward to. Each extracts the target URI / position
//! from its params and runs the matching provider under
//! [`AxleLanguageServer::with_doc`] (panic-trapped, last-good fallback).
//! Lifecycle / notification handlers (`initialize`, `did_*`) stay in
//! `server.rs` — they own the document store and analysis lifecycle.

use std::sync::atomic::Ordering;

use tower_lsp::jsonrpc::{Error, Result as LspResult};
use tower_lsp::lsp_types::request::{GotoDeclarationParams, GotoDeclarationResponse};
use tower_lsp::lsp_types::{
    CallHierarchyIncomingCall, CallHierarchyIncomingCallsParams, CallHierarchyItem,
    CallHierarchyOutgoingCall, CallHierarchyOutgoingCallsParams, CallHierarchyPrepareParams,
    CodeActionOrCommand, CodeActionParams, CompletionItem, CompletionParams, CompletionResponse,
    DocumentDiagnosticParams, DocumentDiagnosticReport, DocumentDiagnosticReportResult,
    DocumentHighlight, DocumentHighlightParams, DocumentSymbolParams, DocumentSymbolResponse,
    FoldingRange, FoldingRangeParams, FullDocumentDiagnosticReport, GotoDefinitionParams,
    GotoDefinitionResponse, Hover, HoverParams, InlayHint, InlayHintParams, Location, Position,
    PrepareRenameResponse, ReferenceParams, RelatedFullDocumentDiagnosticReport, RenameParams,
    SelectionRange, SelectionRangeParams, SemanticTokensParams, SemanticTokensRangeParams,
    SemanticTokensRangeResult, SemanticTokensResult, SignatureHelp, SignatureHelpParams,
    SymbolInformation, TextDocumentPositionParams, Url, WorkspaceEdit, WorkspaceSymbolParams,
};
use tracing::instrument;

use super::dispatch::trapped;
use super::AxleLanguageServer;
use crate::navigation::{call_hierarchy, goto, highlight, references, rename, type_nav};
use crate::outline::{document_symbols, folding, selection, workspace_symbols};
use crate::session::document::Document;
use crate::{
    code_actions, completion, diagnostics, hover, inlay_hints, semantic_tokens, signature_help,
};

impl AxleLanguageServer {
    #[instrument(skip_all)]
    pub(crate) fn on_goto_declaration(
        &self,
        params: GotoDeclarationParams,
    ) -> LspResult<Option<GotoDeclarationResponse>> {
        // Axle has no header/impl split, so a declaration and a
        // definition are the same site — alias to the definition path.
        let cursor = params.text_document_position_params;
        let out = self
            .at_cursor(&cursor, goto::definition_at)
            .map(GotoDeclarationResponse::Scalar);
        Ok(out)
    }

    #[instrument(skip_all)]
    pub(crate) fn on_goto_definition(
        &self,
        params: GotoDefinitionParams,
    ) -> LspResult<Option<GotoDefinitionResponse>> {
        let cursor = params.text_document_position_params;
        let out = self
            .at_cursor(&cursor, goto::definition_at)
            .map(GotoDefinitionResponse::Scalar);
        Ok(out)
    }

    #[instrument(skip_all)]
    pub(crate) fn on_goto_type_definition(
        &self,
        params: GotoDefinitionParams,
    ) -> LspResult<Option<GotoDefinitionResponse>> {
        let cursor = params.text_document_position_params;
        let out = self
            .at_cursor(&cursor, type_nav::type_definition_at)
            .map(GotoDefinitionResponse::Scalar);
        Ok(out)
    }

    #[instrument(skip_all)]
    pub(crate) fn on_goto_implementation(
        &self,
        params: GotoDefinitionParams,
    ) -> LspResult<Option<GotoDefinitionResponse>> {
        let cursor = params.text_document_position_params;
        let out = self
            .at_cursor(&cursor, type_nav::implementation_at)
            .and_then(non_empty)
            .map(GotoDefinitionResponse::Array);
        Ok(out)
    }

    #[instrument(skip_all)]
    pub(crate) fn on_references(
        &self,
        params: ReferenceParams,
    ) -> LspResult<Option<Vec<Location>>> {
        let cursor = params.text_document_position;
        let include_decl = params.context.include_declaration;
        let out = self.at_cursor(&cursor, |doc, uri, pos| {
            references::references_at(doc, uri, pos, include_decl)
        });
        Ok(out)
    }

    #[instrument(skip_all)]
    pub(crate) fn on_prepare_call_hierarchy(
        &self,
        params: CallHierarchyPrepareParams,
    ) -> LspResult<Option<Vec<CallHierarchyItem>>> {
        let cursor = params.text_document_position_params;
        let out = self.at_cursor(&cursor, call_hierarchy::prepare);
        Ok(out)
    }

    #[instrument(skip_all)]
    pub(crate) fn on_incoming_calls(
        &self,
        params: CallHierarchyIncomingCallsParams,
    ) -> LspResult<Option<Vec<CallHierarchyIncomingCall>>> {
        let uri = params.item.uri.clone();
        let item = params.item;
        let out = self.with_doc(&uri, Vec::new(), |doc| call_hierarchy::incoming(doc, &item));
        Ok(Some(out))
    }

    #[instrument(skip_all)]
    pub(crate) fn on_outgoing_calls(
        &self,
        params: CallHierarchyOutgoingCallsParams,
    ) -> LspResult<Option<Vec<CallHierarchyOutgoingCall>>> {
        let uri = params.item.uri.clone();
        let item = params.item;
        let out = self.with_doc(&uri, Vec::new(), |doc| call_hierarchy::outgoing(doc, &item));
        Ok(Some(out))
    }

    #[instrument(skip_all)]
    pub(crate) fn on_document_highlight(
        &self,
        params: DocumentHighlightParams,
    ) -> LspResult<Option<Vec<DocumentHighlight>>> {
        let cursor = params.text_document_position_params;
        let out = self.at_cursor(&cursor, |doc, _, pos| highlight::highlights_at(doc, pos));
        Ok(out)
    }

    #[instrument(skip_all)]
    pub(crate) fn on_hover(&self, params: HoverParams) -> LspResult<Option<Hover>> {
        let cursor = params.text_document_position_params;
        let out = self.at_cursor(&cursor, |doc, _, pos| hover::hover_at(doc, pos));
        Ok(out)
    }

    #[instrument(skip_all)]
    pub(crate) fn on_folding_range(
        &self,
        params: FoldingRangeParams,
    ) -> LspResult<Option<Vec<FoldingRange>>> {
        let uri = params.text_document.uri.clone();
        let out = self.with_doc(&uri, Vec::new(), folding::folding_ranges);
        Ok(non_empty(out))
    }

    #[instrument(skip_all)]
    pub(crate) fn on_selection_range(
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
    pub(crate) fn on_document_symbol(
        &self,
        params: DocumentSymbolParams,
    ) -> LspResult<Option<DocumentSymbolResponse>> {
        let uri = params.text_document.uri.clone();
        let symbols = self.with_doc(&uri, Vec::new(), document_symbols::symbols);
        Ok(non_empty(symbols).map(DocumentSymbolResponse::Nested))
    }

    #[instrument(skip_all)]
    pub(crate) fn on_semantic_tokens_full(
        &self,
        params: SemanticTokensParams,
    ) -> LspResult<Option<SemanticTokensResult>> {
        let uri = params.text_document.uri.clone();
        // Return `None`, not an empty token set, when the document has no
        // current analysis: an empty set tells the client "zero tokens", wiping
        // every colour back to the TextMate grammar mid-edit. `None` keeps the
        // last good tokens until analysis recovers.
        let toks = self.with_doc(&uri, None, |doc| {
            doc.current_analysis().map(|_| semantic_tokens::tokens(doc))
        });
        Ok(toks.map(SemanticTokensResult::Tokens))
    }

    #[instrument(skip_all)]
    pub(crate) fn on_semantic_tokens_range(
        &self,
        params: SemanticTokensRangeParams,
    ) -> LspResult<Option<SemanticTokensRangeResult>> {
        let uri = params.text_document.uri.clone();
        let range = params.range;
        // Same contract as the full request: `None` (keep the client's last
        // good tokens) rather than an empty set (wipe to the grammar) when
        // the current analysis is absent mid-edit.
        let toks = self.with_doc(&uri, None, |doc| {
            doc.current_analysis()
                .map(|_| semantic_tokens::tokens_in_range(doc, range))
        });
        Ok(toks.map(SemanticTokensRangeResult::Tokens))
    }

    #[instrument(skip_all)]
    pub(crate) fn on_inlay_hint(
        &self,
        params: InlayHintParams,
    ) -> LspResult<Option<Vec<InlayHint>>> {
        let uri = params.text_document.uri.clone();
        let range = params.range;
        let hints = self.with_doc(&uri, Vec::new(), |doc| {
            inlay_hints::hints_in_range(doc, range)
        });
        Ok(non_empty(hints))
    }

    #[instrument(skip_all)]
    pub(crate) fn on_completion(
        &self,
        params: CompletionParams,
    ) -> LspResult<Option<CompletionResponse>> {
        let cursor = params.text_document_position;
        let snippets = self.snippet_support.load(Ordering::Relaxed);
        let items = self.at_cursor(&cursor, |doc, _, pos| {
            Some(completion::items(doc, pos, snippets))
        });
        Ok(Some(CompletionResponse::Array(items.unwrap_or_default())))
    }

    #[instrument(skip_all)]
    pub(crate) fn on_completion_resolve(item: CompletionItem) -> LspResult<CompletionItem> {
        // Resolve fills in the highlighted item's documentation from its
        // `data` descriptor. It must never fail the request: a panic in the
        // doc lookup falls back to the item as received (no doc), so the
        // completion list stays usable.
        let fallback = item.clone();
        let resolved = trapped(|| completion::resolve(item));
        Ok(resolved.unwrap_or_else(|reason| {
            tracing::error!(%reason, "completionItem/resolve handler panicked");
            fallback
        }))
    }

    #[instrument(skip_all)]
    pub(crate) fn on_diagnostic(
        &self,
        params: DocumentDiagnosticParams,
    ) -> LspResult<DocumentDiagnosticReportResult> {
        // Pull model: build the report from the already-cached analysis
        // (the same collection the push path publishes), so a client that
        // prefers pulling gets identical diagnostics.
        let uri = params.text_document.uri.clone();
        let items = self.with_doc(&uri, Vec::new(), |doc| match &doc.report {
            Some(report) => diagnostics::collect_for_source(report, report.source_id),
            None => Vec::new(),
        });
        Ok(DocumentDiagnosticReportResult::Report(
            DocumentDiagnosticReport::Full(RelatedFullDocumentDiagnosticReport {
                related_documents: None,
                full_document_diagnostic_report: FullDocumentDiagnosticReport {
                    result_id: None,
                    items,
                },
            }),
        ))
    }

    #[instrument(skip_all)]
    pub(crate) fn on_signature_help(
        &self,
        params: SignatureHelpParams,
    ) -> LspResult<Option<SignatureHelp>> {
        let cursor = params.text_document_position_params;
        let out = self.at_cursor(&cursor, |doc, _, pos| {
            signature_help::signature_at(doc, pos)
        });
        Ok(out)
    }

    #[instrument(skip_all)]
    pub(crate) fn on_code_action(
        &self,
        params: CodeActionParams,
    ) -> LspResult<Option<Vec<CodeActionOrCommand>>> {
        let uri = params.text_document.uri.clone();
        self.reanalysis.asked_about(&uri);
        let actions = self.with_doc(&uri, Vec::new(), |doc| code_actions::actions(doc, &params));
        Ok(non_empty(actions))
    }

    #[instrument(skip_all)]
    pub(crate) fn on_rename(&self, params: RenameParams) -> LspResult<Option<WorkspaceEdit>> {
        let cursor = params.text_document_position;
        let uri = cursor.text_document.uri;
        // A refused rename is an error the author reads, so it does not go
        // through `with_doc`, whose fallback would hide it.
        let Some(doc) = self.documents.get(&uri) else {
            return Ok(None);
        };
        trapped(|| rename::rename(&doc, &uri, cursor.position, &params.new_name)).unwrap_or_else(
            |reason| {
                tracing::error!(?uri, %reason, "rename handler panicked");
                Err(Error::internal_error())
            },
        )
    }

    #[instrument(skip_all)]
    pub(crate) fn on_prepare_rename(
        &self,
        params: TextDocumentPositionParams,
    ) -> LspResult<Option<PrepareRenameResponse>> {
        let out = self.at_cursor(&params, |doc, _, pos| rename::prepare(doc, pos));
        Ok(out)
    }

    #[instrument(skip_all)]
    pub(crate) fn on_symbol(
        &self,
        params: WorkspaceSymbolParams,
    ) -> LspResult<Option<Vec<SymbolInformation>>> {
        let found = trapped(|| workspace_symbols::search(&self.documents, &params.query));
        Ok(non_empty(found.unwrap_or_else(|reason| {
            tracing::error!(%reason, "workspace/symbol handler panicked");
            Vec::new()
        })))
    }

    /// Ask `f` about the document and the place a request names.
    pub(super) fn at_cursor<R>(
        &self,
        cursor: &TextDocumentPositionParams,
        f: impl FnOnce(&Document, &Url, Position) -> Option<R>,
    ) -> Option<R> {
        let uri = &cursor.text_document.uri;
        self.reanalysis.asked_about(uri);
        self.with_doc(uri, None, |doc| f(doc, uri, cursor.position))
    }
}

/// The protocol's `null` stands for "nothing here"; some clients show an empty
/// list as an empty panel.
fn non_empty<T>(found: Vec<T>) -> Option<Vec<T>> {
    match found.is_empty() {
        true => None,
        false => Some(found),
    }
}
