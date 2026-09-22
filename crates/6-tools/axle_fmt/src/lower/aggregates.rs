//! Aggregate-type lowering: `class`, `struct`, `trait`, `enum` and
//! their members.
//!
//! Each body is a brace-delimited member sequence laid out through the
//! shared [`lower_seq`](crate::lower::lower_seq) helper, so interleaved
//! comments and blank-line spacing are preserved the same way they are
//! between top-level items. A member's start offset anchors that
//! sequencing; the synthetic zero-width span carries only the position.

use axle_ast::{
    AxleType, ClassDecl, ClassMember, EnumDecl, ExceptionDecl, Span, StructDecl, WhenBlock,
};

use crate::doc::{concat, indent, text, Doc};
use crate::lower::decls::generic_params;
use crate::lower::member_span::{enum_item_start, member_start, struct_item_start};
use crate::lower::members::{
    enum_item_doc, member_doc, populate_field_align_class, populate_field_align_struct,
    struct_item_doc, EnumItem, StructItem,
};
use crate::lower::types::type_str;
use crate::lower::{lower_seq, lower_seq_spaced, LowerCtx, SeqLevel};

/// Lower a `class` and its members.
pub fn class_doc(cx: &mut LowerCtx, c: &ClassDecl, body_end: u32) -> Doc {
    let head = class_head(c);
    populate_field_align_class(cx, &c.members);
    // Keep the field block visually distinct from the methods: a blank line
    // is guaranteed at the field→non-field boundary even when the author
    // glued them together.
    // A `when` group is not a member, so the member sequence must stop where
    // the first one opens: it drains every comment before the offset it is
    // given, and running it to the body's end would lift the comments written
    // inside the groups out above them.
    let members_end = c.when_blocks.first().map_or(body_end, |w| w.span.start());
    let inner = cx.indented(|cx| {
        let members = members_doc(cx, &c.members, members_end);
        let mut parts: Vec<Doc> = Vec::new();
        if !matches!(&members, Doc::Concat(v) if v.is_empty()) {
            parts.push(members);
        }
        for (i, w) in c.when_blocks.iter().enumerate() {
            let end = c
                .when_blocks
                .get(i + 1)
                .map_or(body_end, |n| n.span.start());
            if !parts.is_empty() {
                parts.push(Doc::HardLine);
                parts.push(Doc::HardLine);
            }
            parts.push(when_doc(cx, w, end));
        }
        concat(parts)
    });
    braced(cx, head, inner)
}

/// The member sequence a `class` and an `exception` body share: fields first,
/// with a blank line guaranteed at the field→non-field boundary even when the
/// author glued them together.
fn members_doc(cx: &mut LowerCtx, members: &[ClassMember], end_pos: u32) -> Doc {
    let src = cx.src;
    lower_seq_spaced(
        cx,
        members,
        |m| zero(member_start(src, m)),
        member_doc,
        end_pos,
        |prev, cur| matches!(prev, ClassMember::Field(_)) && !matches!(cur, ClassMember::Field(_)),
        SeqLevel::Item,
    )
}

/// Lower an `exception` and its members. No `when` groups: they gate on a type
/// parameter, and an exception has none to gate on.
pub fn exception_doc(cx: &mut LowerCtx, e: &ExceptionDecl, body_end: u32) -> Doc {
    let head = exception_head(e);
    populate_field_align_class(cx, &e.members);
    let inner = cx.indented(|cx| members_doc(cx, &e.members, body_end));
    braced(cx, head, inner)
}

/// The `exception Name : Base, Trait…` head. The implicit `Exception` base
/// stays implicit — the parser injects it where the source wrote none, and
/// printing it would add a clause the author did not. It is printed anyway
/// when a trait follows, because the parser reads the *first* `:` entry as the
/// base: dropping it there would promote the first trait into the base slot.
fn exception_head(e: &ExceptionDecl) -> Doc {
    let mut s = format!("exception {}{}", e.name, generic_params(&e.generic_params));
    let mut supertypes: Vec<String> = Vec::new();
    if let Some(base) = &e.base {
        if !is_plain_exception(base) || !e.traits.is_empty() {
            supertypes.push(type_str(base));
        }
    }
    supertypes.extend(e.traits.iter().map(type_str));
    if !supertypes.is_empty() {
        s.push_str(&format!(" : {}", supertypes.join(", ")));
    }
    text(s)
}

/// A `when T : A + B { … }` conditional-method group.
///
/// The methods inside it exist on an instantiation only when the gated type
/// parameter satisfies the bounds, so the group is the only thing that says
/// they are conditional: printed as ordinary members — or, as it was, not
/// printed at all — the class means something else.
fn when_doc(cx: &mut LowerCtx, w: &WhenBlock, end_pos: u32) -> Doc {
    let src = cx.src;
    let head = text(format!("when {} : {}", w.type_param, w.bounds.join(" + ")));
    let items: Vec<StructItem> = w.methods.iter().map(StructItem::Method).collect();
    let inner = cx.indented(|cx| {
        lower_seq(
            cx,
            &items,
            |it| zero(struct_item_start(src, it)),
            struct_item_doc,
            end_pos,
            SeqLevel::Item,
        )
    });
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
    let inner = cx.indented(|cx| {
        lower_seq_spaced(
            cx,
            &items,
            |it| zero(struct_item_start(src, it)),
            struct_item_doc,
            body_end,
            |prev, cur| {
                matches!(prev, StructItem::Field(_)) && matches!(cur, StructItem::Method(_))
            },
            SeqLevel::Item,
        )
    });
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
    let src = cx.src;
    let mut items: Vec<EnumItem> = e.variants.iter().map(EnumItem::Variant).collect();
    items.extend(e.methods.iter().map(EnumItem::Method));
    let inner = cx.indented(|cx| {
        lower_seq_spaced(
            cx,
            &items,
            |it| zero(enum_item_start(src, it)),
            enum_item_doc,
            body_end,
            |prev, cur| matches!(prev, EnumItem::Variant(_)) && matches!(cur, EnumItem::Method(_)),
            SeqLevel::Item,
        )
    });
    braced(cx, head, inner)
}

/// The `class …` head, with the unified `: Base, Trait…` supertype clause.
/// The base (when present) leads the list, followed by the traits.
fn class_head(c: &ClassDecl) -> Doc {
    let keyword = "class ".to_string();
    // The `extern "C"` marker says the layout belongs to the other side of an
    // ABI boundary, so nothing may reorder its fields. Printed without it, the
    // class re-parses as one the compiler is free to rearrange, and the two
    // sides of the boundary describe different memory.
    let marker = c
        .extern_abi
        .map(|abi| format!("extern \"{}\" ", abi.spelling()))
        .unwrap_or_default();
    let mut s = format!(
        "{}{}{}{}",
        marker,
        keyword,
        c.name,
        generic_params(&c.generic_params)
    );
    let mut supertypes: Vec<String> = Vec::new();
    if let Some(base) = &c.base_class {
        supertypes.push(type_str(base));
    }
    supertypes.extend(c.traits.iter().map(type_str));
    if !supertypes.is_empty() {
        s.push_str(&format!(" : {}", supertypes.join(", ")));
    }
    text(s)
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
