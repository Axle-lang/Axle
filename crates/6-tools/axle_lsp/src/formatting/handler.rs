//! The formatting request handlers of [`AxleLanguageServer`].
//!
//! Each takes an owned snapshot of the buffer under the document lock, releases
//! the lock, formats on a blocking thread, and checks the document version
//! before answering: an edit that landed meanwhile makes the edits' positions
//! describe text that no longer exists, so the request fails with
//! `ContentModified` and the client re-asks. A refusal is an error response the
//! client shows, never an empty answer.

use tower_lsp::jsonrpc::{Error, ErrorCode, Result as LspResult};
use tower_lsp::lsp_types::{
    DocumentFormattingParams, DocumentRangeFormattingParams, TextEdit, Url,
};
use tracing::instrument;

use crate::server::AxleLanguageServer;

use super::request::{ClientFormatting, FormatOutcome, FormatRefusal, FormatRequest, FormatScope};
use super::run::format_document;

/// JSON-RPC code of LSP `ContentModified`: the document changed under the request.
const CONTENT_MODIFIED: i64 = -32801;
/// JSON-RPC code of LSP `RequestFailed`: the request was valid and was declined.
const REQUEST_FAILED: i64 = -32803;

impl AxleLanguageServer {
    #[instrument(skip_all)]
    pub(crate) async fn on_formatting(
        &self,
        params: DocumentFormattingParams,
    ) -> LspResult<Option<Vec<TextEdit>>> {
        let client = ClientFormatting::from_options(&params.options);
        self.run_formatting(params.text_document.uri, client, FormatScope::Document)
            .await
    }

    #[instrument(skip_all)]
    pub(crate) async fn on_range_formatting(
        &self,
        params: DocumentRangeFormattingParams,
    ) -> LspResult<Option<Vec<TextEdit>>> {
        let client = ClientFormatting::from_options(&params.options);
        self.run_formatting(
            params.text_document.uri,
            client,
            FormatScope::Range(params.range),
        )
        .await
    }

    async fn run_formatting(
        &self,
        uri: Url,
        client: ClientFormatting,
        scope: FormatScope,
    ) -> LspResult<Option<Vec<TextEdit>>> {
        let Some((request, version)) = self.formatting_snapshot(&uri, client, scope) else {
            return Ok(None);
        };
        let outcome = match tokio::task::spawn_blocking(move || format_document(&request)).await {
            Ok(outcome) => outcome,
            Err(join_error) => {
                tracing::error!(?uri, error = %join_error, "formatting task failed");
                return Err(Error::internal_error());
            }
        };
        if self.documents.get(&uri).map(|doc| doc.version) != Some(version) {
            return Err(failure(
                CONTENT_MODIFIED,
                "The document changed while it was being formatted.".to_string(),
            ));
        }
        match outcome {
            FormatOutcome::Unchanged => Ok(None),
            FormatOutcome::Edits(edits) => Ok(Some(edits)),
            FormatOutcome::Refused(refusal) => Err(refusal.request_failure()),
        }
    }

    /// The buffer as an owned request, with the version it was read at.
    fn formatting_snapshot(
        &self,
        uri: &Url,
        client: ClientFormatting,
        scope: FormatScope,
    ) -> Option<(FormatRequest, i32)> {
        let doc = self.documents.get(uri)?;
        let request = FormatRequest {
            text: doc.text(),
            rope: doc.rope.clone(),
            path: doc.path.clone(),
            client,
            scope,
        };
        Some((request, doc.version))
    }
}

impl FormatRefusal {
    /// The `RequestFailed` response a client shows for this refusal.
    fn request_failure(&self) -> Error {
        failure(REQUEST_FAILED, self.message())
    }
}

fn failure(code: i64, message: String) -> Error {
    Error {
        code: ErrorCode::ServerError(code),
        message: message.into(),
        data: None,
    }
}
