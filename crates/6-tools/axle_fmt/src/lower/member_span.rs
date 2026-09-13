//! Where a member begins in the source text.
//!
//! Pipeline role: the aggregate renderers preserve the author's blank lines
//! between members, and that needs each member's *first* byte — which is not
//! its AST span's start. A span opens at the declaration keyword, while what
//! the reader sees as the member begins at its doc comment, and before that at
//! any annotation. Rendering from the span alone would move every blank line
//! one item down and swallow the comment above the first.
//!
//! Entry: the source text and a member's own span. Exit: an offset into that
//! text, never past the span it was derived from — a scan that finds no
//! boundary answers the span's own start rather than guessing.
//!
//! Split from the renderers because it is a different question: they decide
//! what a member looks like, this decides where the previous one stopped.

use axle_ast::{ClassMember, ExternLink};

use super::members::{EnumItem, StructItem};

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
        ClassMember::Method(fd) => decl_start(src, method_start(src, fd)),
        ClassMember::Constructor(c) => decl_start(src, c.body.span.start()),
        ClassMember::Destructor(b) => decl_start(src, b.span.start()),
    }
}

/// The first byte of the member whose body opens at `anchor`.
///
/// A method, a constructor and a destructor are all anchored on their
/// body's `{`, which is where their trivia is drained from. That is the
/// wrong place to count blank lines from: the author's blank line sits
/// before the `fn` / `constructor` / `drop` keyword, and there is never
/// one between a signature and its own brace — so measuring at the brace
/// reads every member as glued to the one above it and deletes the
/// separation the author wrote.
pub(super) fn decl_start(src: &str, anchor: u32) -> u32 {
    let b = src.as_bytes();
    let mut i = prev_boundary(src, anchor) as usize;
    let stop = (anchor as usize).min(b.len());
    while i < stop {
        if (b[i] as char).is_ascii_whitespace() {
            i += 1;
        } else if b[i] == b'/' && i + 1 < stop && b[i + 1] == b'/' {
            // A line comment before the keyword is trivia the sequence
            // drains itself; stepping over it keeps `take_before` able to.
            while i < stop && b[i] != b'\n' {
                i += 1;
            }
        } else if b[i] == b'/' && i + 1 < stop && b[i + 1] == b'*' {
            i += 2;
            while i + 1 < stop && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(stop);
        } else {
            break;
        }
    }
    i as u32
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
/// boundary (`;`, `{`, or `}`), stepping over any `/* … */` block so a
/// `;` inside a doc comment is not mistaken for the terminator.
fn prev_boundary(src: &str, pos: u32) -> u32 {
    let b = src.as_bytes();
    let mut i = (pos as usize).min(b.len());
    while i > 0 {
        i -= 1;
        if i >= 1 && b[i] == b'/' && b[i - 1] == b'*' {
            i = skip_block_back(b, i - 1);
            continue;
        }
        if matches!(b[i], b';' | b'{' | b'}') {
            return (i + 1) as u32;
        }
    }
    0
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
