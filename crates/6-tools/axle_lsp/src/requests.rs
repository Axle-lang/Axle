//! Request-handler bodies for [`AxleLanguageServer`].
//!
//! The `LanguageServer` trait impl in [`crate::server`] must be a single
//! block, so the per-request logic lives here as inherent `on_*` methods
//! the trait methods forward to. Each extracts the target URI / position
//! from its params and runs the matching provider under
//! [`AxleLanguageServer::with_doc`] (panic-trapped, last-good fallback).
//! Lifecycle / notification handlers (`initialize`, `did_*`) stay in
//! `server.rs` — they own the document store and analysis lifecycle.

use std::panic::AssertUnwindSafe;

use tower_lsp::jsonrpc::Result as LspResult;
use tower_lsp::lsp_types::request::{GotoDeclarationParams, GotoDeclarationResponse};
use tower_lsp::lsp_types::{
    CallHierarchyIncomingCall, CallHierarchyIncomingCallsParams, CallHierarchyItem,
    CallHierarchyOutgoingCall, CallHierarchyOutgoingCallsParams, CallHierarchyPrepareParams,
    CodeActionOrCommand, CodeActionParams, CompletionItem, CompletionParams, CompletionResponse,
    DocumentDiagnosticParams, DocumentDiagnosticReport, DocumentDiagnosticReportResult,
    DocumentFormattingParams, DocumentHighlight, DocumentHighlightParams, DocumentSymbolParams,
    DocumentSymbolResponse, FoldingRange, FoldingRangeParams, FullDocumentDiagnosticReport,
    GotoDefinitionParams, GotoDefinitionResponse, Hover, HoverParams, InlayHint, InlayHintParams,
    Location, PrepareRenameResponse, ReferenceParams, RelatedFullDocumentDiagnosticReport,
    RenameParams, SelectionRange, SelectionRangeParams, SemanticTokensParams,
    SemanticTokensRangeParams, SemanticTokensRangeResult, SemanticTokensResult, SignatureHelp,
    SignatureHelpParams, SymbolInformation, TextDocumentPositionParams, TextEdit, WorkspaceEdit,
    WorkspaceSymbolParams,
};
use tracing::instrument;

use crate::server::AxleLanguageServer;
use crate::{
    call_hierarchy, code_actions, completion, diagnostics, document_symbols, folding, goto,
    highlight, hover, inlay_hints, references, rename, selection, semantic_tokens, signature_help,
    type_nav, workspace_symbols,
};

impl AxleLanguageServer {
    #[instrument(skip_all)]
    pub(crate) fn on_goto_declaration(
        &self,
        params: GotoDeclarationParams,
    ) -> LspResult<Option<GotoDeclarationResponse>> {
        // Axle has no header/impl split, so a declaration and a
        // definition are the same site — alias to the definition path.
        let uri = params
            .text_document_position_params
            .text_document
            .uri
            .clone();
        let pos = params.text_document_position_params.position;
        let out = self
            .with_doc(&uri, None, |doc| goto::definition_at(doc, &uri, pos))
            .map(GotoDeclarationResponse::Scalar);
        Ok(out)
    }

    #[instrument(skip_all)]
    pub(crate) fn on_goto_definition(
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
    pub(crate) fn on_goto_type_definition(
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
    pub(crate) fn on_goto_implementation(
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
    pub(crate) fn on_references(
        &self,
        params: ReferenceParams,
    ) -> LspResult<Option<Vec<Location>>> {
        let uri = params.text_document_position.text_document.uri.clone();
        let pos = params.text_document_position.position;
        let include_decl = params.context.include_declaration;
        let out = self.with_doc(&uri, None, |doc| {
            references::references_at(doc, &uri, pos, include_decl)
        });
        Ok(out)
    }

    #[instrument(skip_all)]
    pub(crate) fn on_prepare_call_hierarchy(
        &self,
        params: CallHierarchyPrepareParams,
    ) -> LspResult<Option<Vec<CallHierarchyItem>>> {
        let uri = params
            .text_document_position_params
            .text_document
            .uri
            .clone();
        let pos = params.text_document_position_params.position;
        let out = self.with_doc(&uri, None, |doc| call_hierarchy::prepare(doc, &uri, pos));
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
    pub(crate) fn on_hover(&self, params: HoverParams) -> LspResult<Option<Hover>> {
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
    pub(crate) fn on_folding_range(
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
        if symbols.is_empty() {
            return Ok(None);
        }
        Ok(Some(DocumentSymbolResponse::Nested(symbols)))
    }

    #[instrument(skip_all)]
    pub(crate) fn on_semantic_tokens_full(
        &self,
        params: SemanticTokensParams,
    ) -> LspResult<Option<SemanticTokensResult>> {
        let uri = params.text_document.uri.clone();
        // Return `None` — not an empty token set — when the document has no
        // current analysis. An empty set tells the client "this document has
        // zero tokens", which wipes every colour and drops the editor back to
        // the TextMate grammar the instant a mid-edit keystroke fails to
        // parse. `None` means "no update", so the client keeps the last good
        // tokens until analysis recovers.
        let toks = self.with_doc(&uri, None, |doc| {
            doc.report
                .as_ref()
                .and_then(|r| r.analysis.as_ref())
                .map(|_| semantic_tokens::tokens(doc))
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
            doc.report
                .as_ref()
                .and_then(|r| r.analysis.as_ref())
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
        if hints.is_empty() {
            return Ok(None);
        }
        Ok(Some(hints))
    }

    #[instrument(skip_all)]
    pub(crate) fn on_completion(
        &self,
        params: CompletionParams,
    ) -> LspResult<Option<CompletionResponse>> {
        let uri = params.text_document_position.text_document.uri.clone();
        let pos = params.text_document_position.position;
        let snippets = self
            .snippet_support
            .load(std::sync::atomic::Ordering::Relaxed);
        let items: Vec<CompletionItem> = self.with_doc(&uri, Vec::new(), |doc| {
            completion::items(doc, pos, snippets)
        });
        Ok(Some(CompletionResponse::Array(items)))
    }

    #[instrument(skip_all)]
    pub(crate) fn on_completion_resolve(&self, item: CompletionItem) -> LspResult<CompletionItem> {
        // Resolve fills in the highlighted item's documentation from its
        // `data` descriptor. It must never fail the request: a panic in the
        // doc lookup falls back to the item as received (no doc), so the
        // completion list stays usable.
        let fallback = item.clone();
        let resolved =
            match std::panic::catch_unwind(AssertUnwindSafe(|| completion::resolve(item))) {
                Ok(r) => r,
                Err(panic) => {
                    tracing::error!(?panic, "completionItem/resolve handler panicked");
                    fallback
                }
            };
        Ok(resolved)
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
    pub(crate) fn on_code_action(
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
    pub(crate) fn on_rename(&self, params: RenameParams) -> LspResult<Option<WorkspaceEdit>> {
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

    #[instrument(skip_all)]
    pub(crate) fn on_prepare_rename(
        &self,
        params: TextDocumentPositionParams,
    ) -> LspResult<Option<PrepareRenameResponse>> {
        let uri = params.text_document.uri.clone();
        let pos = params.position;
        let out = self.with_doc(&uri, None, |doc| rename::prepare(doc, pos));
        Ok(out)
    }

    #[instrument(skip_all)]
    pub(crate) fn on_formatting(
        &self,
        params: DocumentFormattingParams,
    ) -> LspResult<Option<Vec<TextEdit>>> {
        // A formatter error (un-parseable buffer mid-edit) returns `None`
        // rather than failing the request — the edit must never crash.
        let uri = params.text_document.uri.clone();
        let out = self.with_doc(&uri, None, crate::server::format_document);
        Ok(out)
    }

    #[instrument(skip_all)]
    pub(crate) fn on_symbol(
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
}
