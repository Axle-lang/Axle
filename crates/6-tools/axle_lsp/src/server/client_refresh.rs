//! Telling the client that what it drew from the previous analysis can be asked
//! for again.
//!
//! The client asks for colours, lenses and inline hints as soon as a text
//! changes, before the analysis of that text exists, and does not ask twice on
//! its own. Without this message they stay missing or old until the next edit.

use std::sync::OnceLock;

use tokio::task;
use tower_lsp::lsp_types::ClientCapabilities;
use tower_lsp::Client;

/// One kind of answer the client can be asked to request again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Redrawn {
    SemanticTokens,
    CodeLenses,
    InlayHints,
}

/// What the client said it accepts, recorded once at `initialize`.
#[derive(Debug, Default)]
pub(crate) struct RefreshSupport {
    accepted: OnceLock<Vec<Redrawn>>,
}

impl RefreshSupport {
    /// Record what `client` accepts; the first record stands.
    pub(crate) fn record(&self, client: &ClientCapabilities) {
        self.accepted.get_or_init(|| accepted_by(client));
    }

    /// Ask for everything the client accepts. The answers are not waited for: a
    /// slow client must not hold back the next analysis.
    pub(crate) fn ask(&self, client: &Client) {
        for redrawn in self.accepted.get().into_iter().flatten().copied() {
            let client = client.clone();
            task::spawn(async move {
                let asked = match redrawn {
                    Redrawn::SemanticTokens => client.semantic_tokens_refresh().await,
                    Redrawn::CodeLenses => client.code_lens_refresh().await,
                    Redrawn::InlayHints => client.inlay_hint_refresh().await,
                };
                if let Err(error) = asked {
                    tracing::debug!(%error, ?redrawn, "the client refused a refresh");
                }
            });
        }
    }
}

fn accepted_by(client: &ClientCapabilities) -> Vec<Redrawn> {
    let Some(workspace) = client.workspace.as_ref() else {
        return Vec::new();
    };
    let tokens = workspace
        .semantic_tokens
        .as_ref()
        .and_then(|c| c.refresh_support);
    let lenses = workspace.code_lens.as_ref().and_then(|c| c.refresh_support);
    let hints = workspace
        .inlay_hint
        .as_ref()
        .and_then(|c| c.refresh_support);
    [
        (Redrawn::SemanticTokens, tokens),
        (Redrawn::CodeLenses, lenses),
        (Redrawn::InlayHints, hints),
    ]
    .into_iter()
    .filter(|(_, support)| *support == Some(true))
    .map(|(redrawn, _)| redrawn)
    .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn accepted(capabilities: serde_json::Value) -> Vec<Redrawn> {
        let client = serde_json::from_value(capabilities).expect("client capabilities");
        accepted_by(&client)
    }

    #[test]
    fn test_accepted_by_a_client_that_says_nothing_is_empty() {
        assert!(accepted(json!({})).is_empty());
        assert!(accepted(json!({ "workspace": {} })).is_empty());
    }

    #[test]
    fn test_accepted_by_keeps_only_what_is_supported() {
        let client = json!({ "workspace": {
            "semanticTokens": { "refreshSupport": true },
            "codeLens": { "refreshSupport": false },
            "inlayHint": { "refreshSupport": true },
        }});
        assert_eq!(
            accepted(client),
            [Redrawn::SemanticTokens, Redrawn::InlayHints]
        );
    }
}
