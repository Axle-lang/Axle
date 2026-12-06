//! Server capability advertisement.
//!
//! The single place that declares which LSP features the server
//! implements — kept out of the dispatcher so `server.rs` stays a thin
//! routing layer.

use tower_lsp::lsp_types::{
    CallHierarchyServerCapability, CodeActionProviderCapability, CodeLensOptions,
    CompletionOptions, DeclarationCapability, DiagnosticOptions, DiagnosticServerCapabilities,
    DocumentLinkOptions, FoldingRangeProviderCapability, HoverProviderCapability,
    ImplementationProviderCapability, OneOf, RenameOptions, SelectionRangeProviderCapability,
    SemanticTokensFullOptions, SemanticTokensOptions, SemanticTokensServerCapabilities,
    ServerCapabilities, SignatureHelpOptions, TextDocumentSyncCapability, TextDocumentSyncKind,
    TextDocumentSyncOptions, TextDocumentSyncSaveOptions, TypeDefinitionProviderCapability,
    WorkDoneProgressOptions,
};

use crate::semantic_tokens;

/// Build the [`ServerCapabilities`] advertised in `initialize`.
pub fn server_capabilities() -> ServerCapabilities {
    ServerCapabilities {
        // Full-text sync, plus save notifications so a saved sibling
        // refreshes cross-file analysis for open files.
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
        declaration_provider: Some(DeclarationCapability::Simple(true)),
        type_definition_provider: Some(TypeDefinitionProviderCapability::Simple(true)),
        implementation_provider: Some(ImplementationProviderCapability::Simple(true)),
        call_hierarchy_provider: Some(CallHierarchyServerCapability::Simple(true)),
        // `type_hierarchy_provider` has no typed field in lsp-types 0.94;
        // it is advertised by dynamic registration in `server::initialized`.
        document_symbol_provider: Some(OneOf::Left(true)),
        completion_provider: Some(CompletionOptions {
            // Doc text for stdlib items is fetched lazily in
            // `completionItem/resolve`, so the initial list ships only a
            // compact `data` descriptor per item.
            resolve_provider: Some(true),
            // `.` triggers member completion ; `:` covers `::` (scoped
            // paths + import segments) — VS Code fires on every char in
            // the trigger set, so both halves of `::` re-invoke us and the
            // context detector picks up the right shape.
            trigger_characters: Some(vec![".".into(), ":".into()]),
            ..Default::default()
        }),
        signature_help_provider: Some(SignatureHelpOptions {
            trigger_characters: Some(vec!["(".into(), ",".into()]),
            // A comma re-triggers so the active-parameter highlight follows
            // the cursor as the user moves between arguments.
            retrigger_characters: Some(vec![",".into()]),
            work_done_progress_options: WorkDoneProgressOptions::default(),
        }),
        references_provider: Some(OneOf::Left(true)),
        document_highlight_provider: Some(OneOf::Left(true)),
        rename_provider: Some(OneOf::Right(RenameOptions {
            prepare_provider: Some(true),
            work_done_progress_options: WorkDoneProgressOptions::default(),
        })),
        code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
        code_lens_provider: Some(CodeLensOptions {
            // Counts are computed lazily in `codeLens/resolve` so the
            // initial pass only emits ranges.
            resolve_provider: Some(true),
        }),
        document_link_provider: Some(DocumentLinkOptions {
            resolve_provider: Some(false),
            work_done_progress_options: WorkDoneProgressOptions::default(),
        }),
        workspace_symbol_provider: Some(OneOf::Left(true)),
        // Whole-document and range formatting via `axle_fmt` (see
        // `crate::formatting`); both answer with minimal edits.
        document_formatting_provider: Some(OneOf::Left(true)),
        document_range_formatting_provider: Some(OneOf::Left(true)),
        inlay_hint_provider: Some(OneOf::Left(true)),
        folding_range_provider: Some(FoldingRangeProviderCapability::Simple(true)),
        selection_range_provider: Some(SelectionRangeProviderCapability::Simple(true)),
        semantic_tokens_provider: Some(SemanticTokensServerCapabilities::SemanticTokensOptions(
            SemanticTokensOptions {
                // The advertised legend IS the SSOT the collector emits
                // against — types *and* modifiers — so a client can resolve
                // every token's modifier bitset. Building it by hand here
                // (with empty modifiers) would silently drop them.
                legend: semantic_tokens::legend(),
                range: Some(true),
                full: Some(SemanticTokensFullOptions::Bool(true)),
                work_done_progress_options: WorkDoneProgressOptions::default(),
            },
        )),
        // Pull diagnostics: the same lex + parse + sema set the server
        // also pushes. No inter-file dependency tracking in the pull
        // model — the push path already refreshes siblings on save.
        diagnostic_provider: Some(DiagnosticServerCapabilities::Options(DiagnosticOptions {
            identifier: Some("axle".into()),
            inter_file_dependencies: false,
            workspace_diagnostics: false,
            work_done_progress_options: WorkDoneProgressOptions::default(),
        })),
        ..ServerCapabilities::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The advertised semantic-token legend must carry the modifier list,
    /// not an empty one — otherwise a client can't resolve the modifier bits
    /// the collector emits (declaration / static / async / …).
    #[test]
    fn semantic_tokens_legend_advertises_modifiers() {
        let caps = server_capabilities();
        let Some(SemanticTokensServerCapabilities::SemanticTokensOptions(opts)) =
            caps.semantic_tokens_provider
        else {
            panic!("semantic tokens must be advertised as options");
        };
        assert!(
            !opts.legend.token_modifiers.is_empty(),
            "the advertised legend must include token modifiers"
        );
        assert!(!opts.legend.token_types.is_empty());
    }

    /// The editor client maps colours by these exact ids, so the advertised
    /// legend must carry every one of them — the custom ids included.
    #[test]
    fn semantic_tokens_legend_advertises_the_colouring_ids() {
        let caps = server_capabilities();
        let Some(SemanticTokensServerCapabilities::SemanticTokensOptions(opts)) =
            caps.semantic_tokens_provider
        else {
            panic!("semantic tokens must be advertised as options");
        };
        let types: Vec<&str> = opts.legend.token_types.iter().map(|t| t.as_str()).collect();
        for id in [
            "struct",
            "decorator",
            "builtinType",
            "selfKeyword",
            "boolean",
            "nullLiteral",
        ] {
            assert!(types.contains(&id), "token type `{id}` is not advertised");
        }
        let modifiers: Vec<&str> = opts
            .legend
            .token_modifiers
            .iter()
            .map(|m| m.as_str())
            .collect();
        for id in [
            "mutable",
            "defaultLibrary",
            "controlFlow",
            "unsafe",
            "ownership",
        ] {
            assert!(
                modifiers.contains(&id),
                "token modifier `{id}` is not advertised"
            );
        }
    }
}
