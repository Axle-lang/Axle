//! Layer: L4 — Handlers.
//!
//! Distilled introspection of what the compiler actually produced —
//! never a whole-file dump. Each submodule answers a filtered query:
//! [`hir`] the analysed HIR (summary / one function / bounded full),
//! [`llvm`] the emitted `.ll` (summary counts / one function / grep
//! occurrences / bounded full), [`facts`] the sema stamps codegen
//! reads (may_throw, escape, inline hint, …) — where the agent learns
//! what a function *does* — and [`own`] the same view per **binding**:
//! who aliases a variable, who is handed it, and where it is released.
//!
//! Entry: the introspection tools call `hir::render` / `llvm::render` /
//! `facts::render` with the analysed [`crate::compile::Unit`] and a mode.

pub mod ast;
pub mod facts;
pub mod hir;
pub mod llvm;
pub mod matrix;
mod matrix_args;
pub mod own;
pub mod spy;
pub mod trace;
pub mod verify;
pub mod why;

use serde_json::Value;

/// Default byte budget for a `full` dump before truncation.
const DEFAULT_FULL_BYTES: usize = 14_000;
/// Hard ceiling so a caller-supplied `budget` can't ask for an unbounded
/// dump.
const MAX_FULL_BYTES: usize = 200_000;
/// Default and ceiling for grep hits returned in one page.
const DEFAULT_GREP_MAX: usize = 200;
const MAX_GREP_MAX: usize = 2_000;

/// Per-call token budget for the filtered views, from the request's
/// optional `budget` (bytes for `full`) and `max` (grep hits). Lets the
/// agent trade tokens for completeness explicitly.
pub struct Budget {
    pub full_bytes: usize,
    pub grep_max: usize,
}

impl Budget {
    /// Read `budget` / `max` from the request, clamped to sane ceilings.
    pub fn from_args(args: &Value) -> Self {
        let full_bytes = args
            .get("budget")
            .and_then(Value::as_u64)
            .map(|b| b as usize)
            .filter(|b| *b > 0)
            .unwrap_or(DEFAULT_FULL_BYTES)
            .min(MAX_FULL_BYTES);
        let grep_max = args
            .get("max")
            .and_then(Value::as_u64)
            .map(|b| b as usize)
            .filter(|b| *b > 0)
            .unwrap_or(DEFAULT_GREP_MAX)
            .min(MAX_GREP_MAX);
        Self {
            full_bytes,
            grep_max,
        }
    }
}

/// Clamp a text payload to a byte budget on a char boundary. Returns the
/// (possibly shortened) text and whether it was cut — the caller sets
/// `truncated` on the envelope so the reader knows to page.
pub(crate) fn clamp(text: &str, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text.to_string(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_string(), true)
}
