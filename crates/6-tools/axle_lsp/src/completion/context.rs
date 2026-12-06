//! Completion context detection — a lightweight scan of the rope before
//! the cursor (no re-lex / re-parse) that classifies what the cursor sits
//! in, so each context proposes only the relevant items.

use ropey::Rope;
use tower_lsp::lsp_types::Position;

use axle_lexer::token::kw;

use super::lexical_state;
use crate::session::conversions::{position_to_offset, LspLines};
use crate::session::imports;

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
    /// Just after an `@` — a doc-comment tag (`@param`, `@return`, …), a
    /// loop hint (`@vectorize`, `@unroll`) or a declaration annotation
    /// (`@heat`, `@float`, …). The partial tag already typed is left to the
    /// client to filter on.
    AfterAt,
    /// Inside a string literal — suppress completion.
    InString,
    /// Inside a comment — suppress completion.
    InComment,
    /// Right after a word that introduces a name (`var`, `let`, `fn`, …): the
    /// user is inventing an identifier, so nothing existing fits.
    DeclaringName,
}

/// Words after which the next identifier is a fresh name being declared. The
/// declaration words have no `kw` constant; each is a lexer keyword.
const NAME_INTRODUCERS: [&str; 10] = [
    kw::VAR,
    kw::LET,
    kw::CONST,
    "fn",
    "class",
    "struct",
    "enum",
    "trait",
    "type",
    "exception",
];

impl CompletionContext {
    /// What the cursor at `pos` of `rope` sits in, read from the text of its
    /// line before the cursor.
    pub(super) fn detect(rope: &Rope, pos: Position) -> Self {
        let Some(offset) = position_to_offset(rope, pos) else {
            return Self::BareIdent {
                prefix: String::new(),
            };
        };
        let Some(line) = LspLines::range_of(rope, pos.line as usize) else {
            return Self::BareIdent {
                prefix: String::new(),
            };
        };
        let line_start = line.start;
        let prefix_text = rope.byte_slice(line_start..offset as usize).to_string();

        // A string suppresses everything (including a `@` inside it).
        if in_open_string(&prefix_text) {
            return Self::InString;
        }
        // `@tag|` — a doc-comment tag or an annotation name. Checked before
        // the comment suppression below so it fires inside `///` and
        // `/** … */` doc comments as well as in code (annotations).
        {
            let pfx = trailing_identifier(&prefix_text);
            let before = &prefix_text[..prefix_text.len() - pfx.len()];
            if before.ends_with('@') {
                return Self::AfterAt;
            }
        }
        // Otherwise a comment — `//`, `///` or a `/* … */` block spanning lines —
        // suppresses completion.
        if lexical_state::in_comment(rope, offset, || in_line_comment(&prefix_text)) {
            return Self::InComment;
        }

        let trimmed = prefix_text.trim_start();

        // `use foo::bar::|` — back-scan the line for a leading `use `
        // (after optional whitespace).
        if let Some(rest) = trimmed.strip_prefix(imports::USE_PREFIX) {
            let rest = rest.trim_start();
            let segments = split_use_segments(rest);
            return Self::InImport { segments };
        }

        // Trailing-token analysis.
        let bytes = prefix_text.as_bytes();
        let n = bytes.len();

        // `::` immediately before the cursor → scoped path.
        if n >= 2 && bytes[n - 1] == b':' && bytes[n - 2] == b':' {
            let head = &prefix_text[..n - 2];
            let ns = trailing_identifier(head);
            if !ns.is_empty() {
                return Self::AfterScope { namespace_text: ns };
            }
        }

        // `.` immediately before the cursor (and not part of a number).
        if n >= 1 && bytes[n - 1] == b'.' {
            // Skip `..` and `...` (range / spread operators).
            if n >= 2 && bytes[n - 2] == b'.' {
                // fall through to default
            } else {
                return Self::AfterDot {
                    receiver_end: offset - 1,
                };
            }
        }

        // Identifier prefix at the cursor — split off the partial word.
        let prefix = trailing_identifier(&prefix_text);

        // `new ` or `new Pref` → AfterNew (only when prefix is short).
        let before_prefix_len = prefix_text.len() - prefix.len();
        let before_prefix = &prefix_text[..before_prefix_len];

        // `Namespace::partial` — the cursor mid-typing a member after `::`. The
        // check above only fires on an empty partial, so route here too and propose
        // that namespace's members, never the bare-identifier surface (which would
        // dump every stdlib free function).
        if let Some(head) = before_prefix.strip_suffix(imports::PATH_SEP) {
            let ns = trailing_identifier(head);
            if !ns.is_empty() {
                return Self::AfterScope { namespace_text: ns };
            }
        }
        // The whole word before the cursor must be `new`: `renew ` and `knew `
        // are identifiers, not the allocation keyword.
        if trailing_identifier(before_prefix.trim_end()) == kw::NEW {
            return Self::AfterNew;
        }

        let introducer = trailing_identifier(before_prefix.trim_end());
        if before_prefix.ends_with(char::is_whitespace)
            && NAME_INTRODUCERS.contains(&introducer.as_str())
        {
            return Self::DeclaringName;
        }

        // `: ` (type position) — but not `::` which was handled above.
        // Walk back past whitespace; the previous non-ws char must be `:`
        // and the one before that must NOT also be `:`.
        let trimmed_before = before_prefix.trim_end();
        let tb = trimmed_before.as_bytes();
        if !tb.is_empty() && tb[tb.len() - 1] == b':' {
            let prev2 = tb.get(tb.len().wrapping_sub(2)).copied();
            if prev2 != Some(b':') {
                return Self::AfterColon;
            }
        }

        Self::BareIdent { prefix }
    }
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
        if !open {
            // A complete char literal (`'"'`, `'\"'`) is skipped whole, so a
            // quote inside it never opens a string.
            if let Some(len) = char_literal_len(&bytes[i..]) {
                i += len;
                continue;
            }
        }
        if bytes[i] == b'"' && !is_escaped(bytes, i) {
            open = !open;
        }
        i += 1;
    }
    open
}

/// Byte length of a char literal starting at `rest[0]` — `'x'` or `'\x'` —
/// when `rest` begins with one. Multi-byte and `\u{…}` literals are not
/// matched; their quotes enclose no `"`, so skipping them is not needed.
fn char_literal_len(rest: &[u8]) -> Option<usize> {
    const PLAIN_LEN: usize = 3;
    const ESCAPED_LEN: usize = 4;
    if rest.first() != Some(&b'\'') {
        return None;
    }
    match (rest.get(1), rest.get(2), rest.get(3)) {
        (Some(b'\\'), Some(_), Some(b'\'')) => Some(ESCAPED_LEN),
        (Some(c), Some(b'\''), _) if *c != b'\\' => Some(PLAIN_LEN),
        _ => None,
    }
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
    let parts: Vec<&str> = cleaned.split(imports::PATH_SEP).collect();
    let mut segs: Vec<String> = parts.iter().map(|s| s.trim().to_string()).collect();
    // If the cursor is mid-typing a fresh segment after `::`, the
    // last entry is empty — drop it so the parent path is exact.
    if segs.last().map(|s| s.is_empty()).unwrap_or(false) {
        segs.pop();
    } else if !rest.ends_with(imports::PATH_SEP) {
        // Cursor sits inside a partial segment — drop it so the
        // parent is the path up to (but not including) that segment.
        segs.pop();
    }
    segs
}
