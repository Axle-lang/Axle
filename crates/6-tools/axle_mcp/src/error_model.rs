//! Layer: L4 — Handlers.
//!
//! The three-class error model (axiom A3, the anti-scam core). Every
//! failure declares whether it is the *environment* (`TOOLCHAIN`), the
//! *submitted code* (`DOMAIN`), or the *call itself* (`TOOL`) that is at
//! fault — so an agent never spends turns debugging correct Axle code
//! when the real problem is a corrupt toolchain or a bad argument.
//!
//! Entry: the tools build an [`ErrorInfo`] via the constructors here and
//! attach it to an [`crate::envelope::Envelope`].

use serde::Serialize;

/// Which layer is at fault. Drives what the agent should do next.
#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "UPPERCASE")]
pub enum ErrorClass {
    /// Environment broken: LLVM missing, embedded metadata corrupt,
    /// stdlib stale. Repair the env — do NOT edit the Axle code.
    Toolchain,
    /// The submitted Axle code is wrong (an `Exxxx` diagnostic). Fix
    /// the code.
    Domain,
    /// The MCP call is wrong: bad arguments, missing file. Fix the call.
    Tool,
}

/// Who to blame, in the agent's terms. Redundant with [`ErrorClass`] but
/// kept explicit so a reader needs no lookup table.
#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Blame {
    Environment,
    UserCode,
    Mcp,
}

/// A structured failure record. `actionable` is the one line telling the
/// agent what to do; `retryable` says whether re-issuing the identical
/// call could ever succeed without a state change.
#[derive(Serialize)]
pub struct ErrorInfo {
    pub class: ErrorClass,
    pub code: String,
    pub blame: Blame,
    pub message: String,
    pub actionable: String,
    pub retryable: bool,
}

impl ErrorInfo {
    /// Environment fault — the agent must repair/rebuild, not touch its
    /// code. Never retryable until the environment changes.
    pub fn toolchain(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            class: ErrorClass::Toolchain,
            code: code.into(),
            blame: Blame::Environment,
            message: message.into(),
            actionable: "repair the toolchain (run `axle_doctor`); do not edit the Axle code"
                .to_string(),
            retryable: false,
        }
    }

    /// The submitted code is at fault. Carries the count of diagnostics
    /// already attached to the envelope.
    pub fn domain(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            class: ErrorClass::Domain,
            code: code.into(),
            blame: Blame::UserCode,
            message: message.into(),
            actionable: "fix the Axle code per the diagnostics".to_string(),
            retryable: false,
        }
    }

    /// The call itself is malformed. Retryable once the arguments change.
    pub fn tool(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            class: ErrorClass::Tool,
            code: code.into(),
            blame: Blame::Mcp,
            message: message.into(),
            actionable: "correct the call arguments and retry".to_string(),
            retryable: true,
        }
    }

    /// `true` for the `TOOL` class — the only one surfaced to the MCP
    /// transport as a tool error.
    pub fn is_tool(&self) -> bool {
        self.class == ErrorClass::Tool
    }
}
