//! Where a member begins in the source text.
//!
//! Pipeline role: the aggregate renderers preserve the author's blank lines
//! between members, and that needs each member's *first* byte — which is not
//! its AST span's start. A span opens at the declaration keyword, while what
//! the reader sees as the member begins at its doc comment, and before that at
//! any annotation. Rendering from the span alone would move every blank line
//! one item down and swallow the comment above the first.
//!
//! What the sequencer anchors on is therefore the member's declaration
//! keyword: every comment written before it — the doc block, and the banner
//! above the doc — is drained ahead of the member rather than falling into
//! its body.
//!
//! Entry: the source text and a member's own span. Exit: an offset into that
//! text, never past the span it was derived from — a scan that finds no
//! keyword answers the body's own start rather than guessing.
//!
//! Split from the renderers because it is a different question: they decide
//! what a member looks like, this decides where the previous one stopped.

use axle_ast::{ClassMember, ExternLink};

use super::members::{EnumItem, StructItem};
use crate::comments::skip_quoted;

/// The source start offset of a struct member.
pub(super) fn struct_item_start(src: &str, it: &StructItem) -> u32 {
    match it {
        StructItem::Field(f) => f.span.start(),
        StructItem::Method(m) => method_start(src, m),
    }
}

/// The source start offset of an enum body item.
pub(super) fn enum_item_start(src: &str, it: &EnumItem) -> u32 {
    match it {
        EnumItem::Variant(v) => v.span.start(),
        EnumItem::Method(m) => method_start(src, m),
    }
}

/// The source start offset of a class member.
pub(super) fn member_start(src: &str, m: &ClassMember) -> u32 {
    match m {
        ClassMember::Field(f) => f.span.start(),
        ClassMember::Method(fd) => decl_start(src, method_start(src, fd), "fn"),
        ClassMember::Constructor(c) => decl_start(src, c.body.span.start(), "constructor"),
        ClassMember::Destructor(b) => decl_start(src, b.span.start(), "drop"),
    }
}

/// The offset of the declaration keyword — `fn`, `constructor`, `drop` —
/// opening the member whose body opens at `anchor`.
///
/// A method, a constructor and a destructor are all anchored on their
/// body's `{`, which is where their trivia is drained from. That is the
/// wrong place to count blank lines from: the author's blank line sits
/// before the keyword, and there is never one between a signature and its
/// own brace — so measuring at the brace reads every member as glued to the
/// one above it and deletes the separation the author wrote.
///
/// The walk starts at [`prev_boundary`], which bounds the member's leading
/// region on the left without being that region's exact edge: the byte it
/// stops after is a byte like any other, and a member is free to end on a
/// `,`. What settles the member's own start is therefore the keyword, taken
/// as a whole word — everything the bound let in is stepped over on the way,
/// so a field declaration above cannot answer for the member below it.
pub(super) fn decl_start(src: &str, anchor: u32, keyword: &str) -> u32 {
    let b = src.as_bytes();
    let stop = (anchor as usize).min(b.len());
    let mut i = prev_boundary(src, anchor) as usize;
    while i < stop {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c == b'/' && i + 1 < stop && b[i + 1] == b'/' {
            // A line comment before the keyword is trivia the sequence
            // drains itself; stepping over it keeps `take_before` able to.
            while i < stop && b[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && i + 1 < stop && b[i + 1] == b'*' {
            i += 2;
            while i + 1 < stop && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(stop);
        } else if c == b'"' || c == b'\'' {
            i = skip_quoted(b, i, c).min(stop);
        } else if keyword_at(b, i, keyword) {
            return i as u32;
        } else {
            i += 1;
        }
    }
    anchor
}

/// Whether the whole word `keyword` opens at `i` — the bytes match and
/// neither side continues into a longer identifier.
fn keyword_at(b: &[u8], i: usize, keyword: &str) -> bool {
    let k = keyword.as_bytes();
    if !b[i..].starts_with(k) {
        return false;
    }
    let continues_here = b.get(i + k.len()).copied().is_some_and(is_ident_byte);
    let continues_before = i > 0 && is_ident_byte(b[i - 1]);
    !continues_here && !continues_before
}

/// Whether `c` can continue an identifier.
fn is_ident_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// A method's start offset for sequencing. A concrete method anchors on
/// its body's `{`. A `extern "C"` / `abstract` method has an empty body whose
/// span is the *next* token after the terminating `;` — and since the
/// lexer skips doc comments, that token is the following member's
/// declaration keyword, *past* its leading doc. Anchoring there would
/// drain the next member's doc onto this one (breaking idempotency), so a
/// no-body method anchors just after its own `;` instead, found by
/// scanning back to the previous member boundary (skipping any block
/// comment in between).
fn method_start(src: &str, fd: &axle_ast::FunctionDecl) -> u32 {
    let anchor = fd.body.span.start();
    if matches!(fd.extern_link, Some(ExternLink::Import(_))) {
        prev_boundary(src, anchor)
    } else {
        anchor
    }
}

/// Scan back from `pos` to the byte just after the nearest member
/// boundary (`;`, `{`, or `}`), stepping over the comment bodies met on the
/// way so a `;` written inside one is not mistaken for the terminator.
///
/// The answer is a *lower* bound on where the previous member ended, and
/// deliberately no more: a member may end on a `,`, and no scanner that reads
/// bytes can tell that comma from the one inside a signature.
/// [`decl_start`] tolerates an early bound by searching forward for the
/// member's own keyword; what it cannot tolerate is a bound that lands
/// *inside* a comment, where it would read prose as code.
fn prev_boundary(src: &str, pos: u32) -> u32 {
    let b = src.as_bytes();
    let mut i = (pos as usize).min(b.len());
    while i > 0 {
        i -= 1;
        if i >= 1 && b[i] == b'/' && b[i - 1] == b'*' {
            i = skip_block_back(b, i - 1);
            continue;
        }
        if b[i] == b'\n' && opens_a_line_comment(b, i) {
            i = line_start(b, i);
            continue;
        }
        if matches!(b[i], b';' | b'{' | b'}') {
            return (i + 1) as u32;
        }
    }
    0
}

/// The index of the first byte of the line whose terminator sits at `end`.
fn line_start(b: &[u8], end: usize) -> usize {
    let mut s = end;
    while s > 0 && b[s - 1] != b'\n' {
        s -= 1;
    }
    s
}

/// Whether the line terminated at `end` opens with `//` — a line comment is
/// one lexical unit, and its body is not source code.
fn opens_a_line_comment(b: &[u8], end: usize) -> bool {
    let mut s = line_start(b, end);
    while s < end && matches!(b[s], b' ' | b'\t' | b'\r') {
        s += 1;
    }
    s + 1 < end && b[s] == b'/' && b[s + 1] == b'/'
}

/// Given `close` pointing at the `*` of a closing `*/`, return the index
/// of the `/` opening the matching `/*` (or 0 if unterminated).
fn skip_block_back(b: &[u8], close: usize) -> usize {
    let mut i = close;
    while i >= 1 {
        i -= 1;
        if b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'*' {
            return i;
        }
    }
    0
}
