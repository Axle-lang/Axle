//! Aggregate-type lowering: `class`, `struct`, `trait`, `enum` and
//! their members.
//!
//! Each body is a brace-delimited member sequence laid out through the
//! shared [`lower_seq`](crate::lower::lower_seq) helper, so interleaved
//! comments and blank-line spacing are preserved the same way they are
//! between top-level items. A member's start offset anchors that
//! sequencing; the synthetic zero-width span carries only the position.

use crate::doc::{concat, indent, text, Doc};
use crate::lower::decls::{
    annotation_doc, function_decl_doc, generic_params, params_doc, throws_doc,
};
use crate::lower::exprs::lower_expr;
use crate::lower::types::type_str;
use crate::lower::{
    blank_lines_before, lower_block, lower_seq, lower_seq_spaced, LowerCtx, SeqLevel,
    ALIGN_MAX_SPREAD,
};
use axle_ast::{
    AxleType, ClassDecl, ClassMember, ConstructorDecl, EnumDecl, EnumVariant, Mutability, Span,
    StructDecl, StructField,
};

/// Lower a `class` (or desugared `exception`) and its members.
pub fn class_doc(cx: &mut LowerCtx, c: &ClassDecl, body_end: u32) -> Doc {
    let head = class_head(c);
    populate_field_align_class(cx, &c.members);
    let src = cx.src;
    // Keep the field block visually distinct from the methods: a blank line
    // is guaranteed at the field→non-field boundary even when the author
    // glued them together.
    let inner = lower_seq_spaced(
        cx,
        &c.members,
        |m| zero(member_start(src, m)),
        member_doc,
        body_end,
        |prev, cur| matches!(prev, ClassMember::Field(_)) && !matches!(cur, ClassMember::Field(_)),
        SeqLevel::Item,
    );
    braced(cx, head, inner)
}

/// Lower a `struct` — its fields then its methods.
pub fn struct_doc(cx: &mut LowerCtx, s: &StructDecl, body_end: u32) -> Doc {
    populate_field_align_struct(cx, &s.fields);
    let mut items: Vec<StructItem> = Vec::new();
    for f in &s.fields {
        items.push(StructItem::Field(f));
    }
    for m in &s.methods {
        items.push(StructItem::Method(m));
    }
    // The `extern "C"` marker is part of the declaration, not decoration:
    // it says the layout belongs to the other side of an ABI boundary.
    // Printing the struct without it would hand back a source that
    // compiles and describes different memory.
    let head = text(format!(
        "{}struct {}{}{}",
        s.extern_abi
            .map(|abi| format!("extern \"{}\" ", abi.spelling()))
            .unwrap_or_default(),
        s.name,
        generic_params(&s.generic_params),
        supertype_suffix(&s.implements)
    ));
    let src = cx.src;
    let inner = lower_seq_spaced(
        cx,
        &items,
        |it| zero(struct_item_start(src, it)),
        struct_item_doc,
        body_end,
        |prev, cur| matches!(prev, StructItem::Field(_)) && matches!(cur, StructItem::Method(_)),
        SeqLevel::Item,
    );
    braced(cx, head, inner)
}

/// Lower an `enum` and its variants. The supertype clause carries the
/// optional backing type first, then any trait names:
/// `enum Flags : i32, Serialize`.
pub fn enum_doc(cx: &mut LowerCtx, e: &EnumDecl, body_end: u32) -> Doc {
    let mut supertypes: Vec<String> = Vec::new();
    if let Some(ty) = &e.backing {
        supertypes.push(type_str(ty));
    }
    supertypes.extend(e.implements.iter().cloned());
    let clause = if supertypes.is_empty() {
        String::new()
    } else {
        format!(" : {}", supertypes.join(", "))
    };
    let head = text(format!("enum {}{}", e.name, clause));
    let inner = lower_seq(
        cx,
        &e.variants,
        |v| zero(v.span.start()),
        variant_doc,
        body_end,
        SeqLevel::Item,
    );
    braced(cx, head, inner)
}

/// The `class …` / `exception …` head, with the unified `: Base, Trait…`
/// supertype clause. The base (when present) leads the list, followed by
/// the traits. An `exception`'s implicit `Exception` base is left implicit.
fn class_head(c: &ClassDecl) -> Doc {
    let keyword = if c.is_exception {
        "exception ".to_string()
    } else {
        "class ".to_string()
    };
    let mut s = format!("{}{}{}", keyword, c.name, generic_params(&c.generic_params));
    let mut supertypes: Vec<String> = Vec::new();
    if let Some(base) = &c.base_class {
        if !(c.is_exception && is_plain_exception(base)) {
            supertypes.push(type_str(base));
        }
    }
    supertypes.extend(c.traits.iter().map(type_str));
    if !supertypes.is_empty() {
        s.push_str(&format!(" : {}", supertypes.join(", ")));
    }
    text(s)
}

/// Lower one class member.
fn member_doc(cx: &mut LowerCtx, m: &ClassMember) -> Doc {
    match m {
        ClassMember::Field(f) => field_doc(cx, f),
        ClassMember::Method(fd) => method_doc(cx, fd),
        ClassMember::Constructor(c) => constructor_doc(cx, c),
        ClassMember::Destructor(b) => {
            let body = lower_block(cx, b);
            attach_block(cx, text("drop()"), body)
        }
    }
}

/// A `constructor(params) [! throws]` followed by its body.
fn constructor_doc(cx: &mut LowerCtx, c: &ConstructorDecl) -> Doc {
    let head = concat(vec![
        text("constructor"),
        params_doc(cx, &c.params),
        throws_doc(&c.throws),
    ]);
    let body = lower_block(cx, &c.body);
    attach_block(cx, head, body)
}

/// The text of a field declaration up to (but not including) the ` : ` — its
/// visibility / mutability modifiers and name. The `:`-alignment pass pads
/// this to a shared width across a run of sibling fields.
fn field_prefix(f: &StructField) -> String {
    let mut head = String::new();
    if let Some(marker) = f.visibility.marker() {
        head.push_str(marker);
        head.push(' ');
    }
    if f.mutability == Mutability::Const {
        head.push_str("const ");
    }
    if f.is_readonly {
        head.push_str("readonly ");
    }
    if f.is_volatile {
        head.push_str("volatile ");
    }
    head.push_str(&f.name);
    head
}

/// A field declaration ending in `;`, with its annotations on their own
/// preceding lines. The name part is padded to `cx.field_align` (when the
/// field is part of an aligned run) so a block of fields lines their `:` —
/// and therefore their types — up.
fn field_doc(cx: &mut LowerCtx, f: &StructField) -> Doc {
    let mut parts: Vec<Doc> = Vec::new();
    for ann in &f.annotations {
        // Field annotations carry no arguments in the parsed surface, so
        // the bare `@Name` form round-trips them.
        parts.push(text(format!("@{}", ann.name)));
        parts.push(Doc::HardLine);
    }
    let prefix = field_prefix(f);
    let width = cx
        .field_align
        .get(&f.span.start())
        .copied()
        .unwrap_or_else(|| prefix.chars().count());
    let mut head = format!("{prefix:<width$} : ");
    if f.is_shared {
        head.push_str("shared ");
    }
    head.push_str(&type_str(&f.field_type));
    parts.push(text(head));
    // A field's default is not decoration: it is what makes the field
    // optional in a brace literal, so dropping it turns every `T { … }`
    // that omitted the field into an E0743.
    if let Some(default) = &f.default {
        parts.push(text(" = "));
        parts.push(lower_expr(cx, default));
    }
    parts.push(text(";"));
    concat(parts)
}

/// Populate `cx.field_align` for a class body: within each run of fields that
/// are adjacent (no intervening method / constructor / destructor) and
/// unbroken by a blank line, pad every name part to the run's widest so their
/// `:` align. A run shorter than two fields, or whose width spread exceeds
/// [`ALIGN_MAX_SPREAD`], is left at natural width ("within reason").
fn populate_field_align_class(cx: &mut LowerCtx, members: &[ClassMember]) {
    let mut group: Vec<(u32, usize)> = Vec::new();
    for m in members {
        match m {
            ClassMember::Field(f) => group.push((f.span.start(), field_prefix(f).chars().count())),
            _ => {
                let g = std::mem::take(&mut group);
                align_field_group(cx, &g);
            }
        }
    }
    align_field_group(cx, &group);
}

/// As [`populate_field_align_class`], for a struct's field list (the struct
/// grammar groups fields together, so they form a single contiguous group).
fn populate_field_align_struct(cx: &mut LowerCtx, fields: &[StructField]) {
    let group: Vec<(u32, usize)> = fields
        .iter()
        .map(|f| (f.span.start(), field_prefix(f).chars().count()))
        .collect();
    align_field_group(cx, &group);
}

/// Split a contiguous field group into blank-line-separated runs and align
/// each. Each entry is `(field source start, name-part width)`.
fn align_field_group(cx: &mut LowerCtx, group: &[(u32, usize)]) {
    let mut i = 0;
    while i < group.len() {
        let mut j = i + 1;
        while j < group.len() && blank_lines_before(cx.src, group[j].0, 1) == 0 {
            j += 1;
        }
        let run = &group[i..j];
        if run.len() >= 2 {
            let max = run.iter().map(|&(_, w)| w).max().unwrap_or(0);
            let min = run.iter().map(|&(_, w)| w).min().unwrap_or(0);
            if max - min <= ALIGN_MAX_SPREAD {
                for &(start, _) in run {
                    cx.field_align.insert(start, max);
                }
            }
        }
        i = j;
    }
}

/// An enum variant, terminated by `,`.
fn variant_doc(cx: &mut LowerCtx, v: &EnumVariant) -> Doc {
    let mut head = v.name.clone();
    if !v.fields.is_empty() {
        let tys: Vec<String> = v.fields.iter().map(type_str).collect();
        head.push_str(&format!("({})", tys.join(", ")));
    }
    let mut parts = vec![text(head)];
    if let Some(disc) = &v.discriminant {
        parts.push(text(" = "));
        parts.push(lower_expr(cx, disc));
    }
    parts.push(text(","));
    concat(parts)
}

/// A struct member — a field or a method — addressed for the sequencer.
enum StructItem<'a> {
    Field(&'a StructField),
    Method(&'a axle_ast::FunctionDecl),
}

/// Lower one struct member.
fn struct_item_doc(cx: &mut LowerCtx, it: &StructItem) -> Doc {
    match it {
        StructItem::Field(f) => field_doc(cx, f),
        StructItem::Method(m) => method_doc(cx, m),
    }
}

/// A method, with the annotations and the visibility a top-level declaration
/// gets from [`lower_decl`](crate::lower::decls::lower_decl).
///
/// A method does not travel through that path — a class member is lowered
/// straight to its own kind — so both have to be put back here or they are
/// dropped, and each loss is silent in its own way. A formatter that drops
/// `pub` rewrites the library's public surface into a private one; one that
/// drops an annotation removes a directive the compiler acts on — `@upsert`,
/// `@vectorize(disable)` — leaving source that still compiles and no longer
/// says what it meant. Neither can live in `fn_modifiers` instead: the
/// top-level path emits both already, and a function would carry them twice.
fn method_doc(cx: &mut LowerCtx, fd: &axle_ast::FunctionDecl) -> Doc {
    let mut parts: Vec<Doc> = Vec::new();
    for ann in &fd.annotations {
        parts.push(annotation_doc(cx, ann));
        parts.push(Doc::HardLine);
    }
    if let Some(marker) = fd.visibility.marker() {
        parts.push(text(format!("{marker} ")));
    }
    parts.push(function_decl_doc(cx, fd));
    concat(parts)
}

/// The source start offset of a struct member.
fn struct_item_start(src: &str, it: &StructItem) -> u32 {
    match it {
        StructItem::Field(f) => f.span.start(),
        StructItem::Method(m) => method_start(src, m),
    }
}

/// The source start offset of a class member.
fn member_start(src: &str, m: &ClassMember) -> u32 {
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
fn decl_start(src: &str, anchor: u32) -> u32 {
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
    if matches!(fd.extern_link, Some(axle_ast::ExternLink::Import(_))) {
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

/// Wrap a brace-delimited body around `head`, honouring the brace-
/// placement config; an empty body collapses to ` {}`.
fn braced(cx: &LowerCtx, head: Doc, inner: Doc) -> Doc {
    if matches!(&inner, Doc::Concat(v) if v.is_empty()) {
        return concat(vec![head, text(" {}")]);
    }
    let open = if cx.cfg.brace_on_same_line {
        concat(vec![head, text(" {")])
    } else {
        concat(vec![head, Doc::HardLine, text("{")])
    };
    concat(vec![
        open,
        indent(concat(vec![Doc::HardLine, inner])),
        Doc::HardLine,
        text("}"),
    ])
}

/// Attach an already-lowered block to `head`, honouring brace placement.
fn attach_block(cx: &LowerCtx, head: Doc, body: Doc) -> Doc {
    if cx.cfg.brace_on_same_line {
        concat(vec![head, text(" "), body])
    } else {
        concat(vec![head, Doc::HardLine, body])
    }
}

/// A zero-width span carrying only a position (the sequencer needs a
/// start; member ends are not tracked).
fn zero(pos: u32) -> Span {
    Span::new(pos, pos)
}

/// `true` when `base` is the bare `Exception` type an `exception` derives
/// implicitly.
fn is_plain_exception(base: &AxleType) -> bool {
    matches!(base, AxleType::Named { name, generic_args, .. }
        if name == "Exception" && generic_args.is_empty())
}

/// ` : A, B` supertype clause for a non-empty list, else nothing.
fn supertype_suffix(impls: &[String]) -> String {
    if impls.is_empty() {
        String::new()
    } else {
        format!(" : {}", impls.join(", "))
    }
}
