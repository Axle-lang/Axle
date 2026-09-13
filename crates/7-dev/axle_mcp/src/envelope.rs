//! Layer: L4 — Handlers.
//!
//! The universal response envelope every tool returns. The contract
//! (axiom A1, verdict-first): a reader decides the next move from
//! `verdict` + `summary` alone, without parsing `data`. `data` is
//! populated only when the call asked for it (a `mode`/`select`), and
//! is always bounded — a truncated payload sets `truncated: true`.
//!
//! Entry: a tool builds an [`Envelope`] with the constructors here and
//! hands it to the protocol layer, which serialises it as the text
//! content of an MCP `tools/call` result.

use serde::Serialize;
use serde_json::Value;

use crate::error_model::ErrorInfo;

/// Business-level outcome keyword, read first by the agent. Distinct
/// from JSON-RPC transport success: a tool can run cleanly (`ok` at the
/// protocol layer) yet return `verdict: "fail"` for a rejected program.
#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Pass,
    Fail,
    Stale,
    Fresh,
    Broken,
    Degraded,
    Empty,
    Created,
    Deleted,
    Blocked,
}

/// The universal tool response. Absent fields are omitted from the JSON
/// so the common (`verdict` + `summary`) case stays a two-field object.
#[derive(Serialize)]
pub struct Envelope {
    pub verdict: Verdict,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<Value>,
    #[serde(skip_serializing_if = "is_false")]
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorInfo>,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_false(b: &bool) -> bool {
    !*b
}

impl Envelope {
    /// A bare verdict + summary, no payload. The cheapest response.
    pub fn new(verdict: Verdict, summary: impl Into<String>) -> Self {
        Self {
            verdict,
            summary: summary.into(),
            data: None,
            diagnostics: Vec::new(),
            truncated: false,
            error: None,
        }
    }

    /// Shorthand for a `pass` verdict.
    pub fn pass(summary: impl Into<String>) -> Self {
        Self::new(Verdict::Pass, summary)
    }

    /// Attach the structured payload (`format:"full"` / a `mode` query).
    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }

    /// Attach the per-diagnostic list (compile / check paths).
    pub fn with_diagnostics(mut self, diagnostics: Vec<Value>) -> Self {
        self.diagnostics = diagnostics;
        self
    }

    /// Mark the payload as bounded-and-cut so the reader knows to page.
    pub fn truncated(mut self, truncated: bool) -> Self {
        self.truncated = truncated;
        self
    }

    /// Attach the three-class error record (see [`ErrorInfo`]).
    pub fn with_error(mut self, error: ErrorInfo) -> Self {
        self.error = Some(error);
        self
    }

    /// `true` when this envelope carries a `TOOL`-class error — the one
    /// case surfaced to the transport as an MCP tool error so the client
    /// flags a malformed call rather than a rejected program.
    pub fn is_tool_error(&self) -> bool {
        self.error.as_ref().is_some_and(ErrorInfo::is_tool)
    }
}
