//! Completion context detection — a lightweight scan of the rope before
//! the cursor (no re-lex / re-parse) that classifies what the cursor sits
//! in, so each context proposes only the relevant items.

use ropey::Rope;
use tower_lsp::lsp_types::Position;

use crate::conversions::position_to_offset;

#[derive(Debug, Clone)]
pub(super) enum CompletionContext {
    /// `receiver.|` — `receiver_end` is the byte offset of the `.`.
    AfterDot { receiver_end: u32 },
    /// `Namespace::|` — `namespace_text` is the segment immediately
    /// before `::`.
    AfterScope { namespace_text: String },
    /// `use a::b::|` — `segments` is the already-typed path
    /// components (`["std", "io"]` for `use std::io::|`).
    InImport { segments: Vec<String> },
    /// `let x : |` / `fn f(x : |` — type position.
    AfterColon,
    /// `new |`
    AfterNew,
    /// Plain identifier in expression position. `prefix` is the
    /// partial word the user already typed.
    BareIdent { prefix: String },
    /// Just after an `@` — a doc-comment tag (`@param`, `@return`, …)
    /// or an annotation name (`@vectorize`, `@inline`, …). The partial
    /// tag already typed is left to the client to filter on.
    AfterAt,
    /// Inside a string literal — suppress completion.
    InString,
    /// Inside a comment — suppress completion.
    InComment,
}

pub(super) fn detect_context(rope: &Rope, pos: Position) -> CompletionContext {
    let Some(offset) = position_to_offset(rope, pos) else {
        return CompletionContext::BareIdent {
            prefix: String::new(),
        };
    };
    let line_idx = pos.line as usize;
    let line_start = rope.line_to_byte(line_idx);
    let prefix_text = rope.byte_slice(line_start..offset as usize).to_string();

    // A string suppresses everything (including a `@` inside it).
    if in_open_string(&prefix_text) {
        return CompletionContext::InString;
    }
    // `@tag|` — a doc-comment tag or an annotation name. Checked before
    // the comment suppression below so it fires inside `///` and
    // `/** … */` doc comments as well as in code (annotations).
    {
        let pfx = trailing_identifier(&prefix_text);
        let before = &prefix_text[..prefix_text.len() - pfx.len()];
        if before.ends_with('@') {
            return CompletionContext::AfterAt;
        }
    }
    // Otherwise a `//` / `///` line comment suppresses completion.
    if in_line_comment(&prefix_text) {
        return CompletionContext::InComment;
    }

    let trimmed = prefix_text.trim_start();

    // `use foo::bar::|` — back-scan the line for a leading `use `
    // (after optional whitespace).
    if let Some(rest) = trimmed.strip_prefix(crate::imports::USE_PREFIX) {
        let rest = rest.trim_start();
        let segments = split_use_segments(rest);
        return CompletionContext::InImport { segments };
    }

    // Trailing-token analysis.
    let bytes = prefix_text.as_bytes();
    let n = bytes.len();

    // `::` immediately before the cursor → scoped path.
    if n >= 2 && bytes[n - 1] == b':' && bytes[n - 2] == b':' {
        let head = &prefix_text[..n - 2];
        let ns = trailing_identifier(head);
        if !ns.is_empty() {
            return CompletionContext::AfterScope { namespace_text: ns };
        }
    }

    // `.` immediately before the cursor (and not part of a number).
    if n >= 1 && bytes[n - 1] == b'.' {
        // Skip `..` and `...` (range / spread operators).
        if n >= 2 && bytes[n - 2] == b'.' {
            // fall through to default
        } else {
            return CompletionContext::AfterDot {
                receiver_end: offset - 1,
            };
        }
    }

    // Identifier prefix at the cursor — split off the partial word.
    let prefix = trailing_identifier(&prefix_text);

    // `new ` or `new Pref` → AfterNew (only when prefix is short).
    let before_prefix_len = prefix_text.len() - prefix.len();
    let before_prefix = &prefix_text[..before_prefix_len];

    // `Namespace::partial` — the cursor is mid-typing a member after `::`
    // (`Console::pr|`). The `::`-immediately-before check above only fires
    // on an empty partial; here the partial word is a client-side filter,
    // so still route to the scope so completion proposes that namespace's
    // members, NEVER the bare-identifier surface (which would dump every
    // stdlib free function).
    if let Some(head) = before_prefix.strip_suffix(crate::imports::PATH_SEP) {
        let ns = trailing_identifier(head);
        if !ns.is_empty() {
            return CompletionContext::AfterScope { namespace_text: ns };
        }
    }
    if before_prefix.trim_end().ends_with("new") {
        return CompletionContext::AfterNew;
    }

    // `: ` (type position) — but not `::` which was handled above.
    // Walk back past whitespace; the previous non-ws char must be `:`
    // and the one before that must NOT also be `:`.
    let trimmed_before = before_prefix.trim_end();
    let tb = trimmed_before.as_bytes();
    if !tb.is_empty() && tb[tb.len() - 1] == b':' {
        let prev2 = tb.get(tb.len().wrapping_sub(2)).copied();
        if prev2 != Some(b':') {
            return CompletionContext::AfterColon;
        }
    }

    CompletionContext::BareIdent { prefix }
}

fn in_line_comment(line_prefix: &str) -> bool {
    let bytes = line_prefix.as_bytes();
    let mut i = 0;
    let mut in_string = false;
    while i + 1 < bytes.len() {
        match bytes[i] {
            b'"' if !is_escaped(bytes, i) => in_string = !in_string,
            b'/' if !in_string && bytes[i + 1] == b'/' => return true,
            _ => {}
        }
        i += 1;
    }
    false
}

fn in_open_string(line_prefix: &str) -> bool {
    let bytes = line_prefix.as_bytes();
    let mut open = false;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' && !is_escaped(bytes, i) {
            open = !open;
        }
        i += 1;
    }
    open
}

fn is_escaped(bytes: &[u8], i: usize) -> bool {
    let mut count = 0;
    let mut j = i;
    while j > 0 && bytes[j - 1] == b'\\' {
        count += 1;
        j -= 1;
    }
    count % 2 == 1
}

pub(super) fn trailing_identifier(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut start = bytes.len();
    while start > 0 {
        let c = bytes[start - 1];
        if c.is_ascii_alphanumeric() || c == b'_' {
            start -= 1;
        } else {
            break;
        }
    }
    text[start..].to_string()
}

fn split_use_segments(rest: &str) -> Vec<String> {
    // Trim trailing partial segment if present so the caller can
    // resolve the *parent* path; the partial word is implicitly used
    // as a client-side filter.
    let cleaned = rest.trim_end();
    if cleaned.is_empty() {
        return Vec::new();
    }
    let parts: Vec<&str> = cleaned.split(crate::imports::PATH_SEP).collect();
    let mut segs: Vec<String> = parts.iter().map(|s| s.trim().to_string()).collect();
    // If the cursor is mid-typing a fresh segment after `::`, the
    // last entry is empty — drop it so the parent path is exact.
    if segs.last().map(|s| s.is_empty()).unwrap_or(false) {
        segs.pop();
    } else if !rest.ends_with(crate::imports::PATH_SEP) {
        // Cursor sits inside a partial segment — drop it so the
        // parent is the path up to (but not including) that segment.
        segs.pop();
    }
    segs
}
