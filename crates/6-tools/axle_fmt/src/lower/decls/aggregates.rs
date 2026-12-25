//! Aggregate-type lowering: `class`, `struct`, `trait`, `enum` and
//! their members.
//!
//! Each body is a brace-delimited member sequence laid out through the
//! shared [`lower_seq`](crate::lower::lower_seq) helper, so interleaved
//! comments and blank-line spacing are preserved the same way they are
//! between top-level items. A member's start offset anchors that
//! sequencing; the synthetic zero-width span carries only the position.

use axle_ast::declaration::{
    ClassDecl, ClassMember, EnumDecl, ExceptionDecl, StructDecl, WhenBlock,
};
use axle_ast::types::AxleType;
use axle_ast::Span;

use super::head::{DeclHead, HeadKeyword};
use super::member_span::{enum_item_start, member_start, struct_item_start};
use super::members::{
    enum_item_doc, member_doc, populate_decl_field_cols_class, populate_decl_field_cols_struct,
    struct_item_doc, EnumItem, StructItem,
};
use crate::doc::Doc;
use crate::lower::decls::types::{bound_list, TypeList};
use crate::lower::layout::braces::braced;
use crate::lower::{lower_seq, lower_seq_spaced, LowerCtx, Separation, SeqLevel};

/// Lower a `class` and its members.
pub fn class_doc(cx: &mut LowerCtx, c: &ClassDecl, body_end: u32) -> Doc {
    let head = class_head(c);
    populate_decl_field_cols_class(cx, &c.members);
    // Keep the field block visually distinct from the methods: a blank line
    // is guaranteed at the field→non-field boundary even when the author
    // glued them.
    //
    // A `when` group is not a member, so the member sequence must stop where
    // the first one opens: it drains every comment before its offset, and
    // running it to the body's end would lift the groups' comments above them.
    let members_end = c.when_blocks.first().map_or(body_end, |w| w.span.start());
    let inner = cx.indented(|cx| {
        let members = members_doc(cx, &c.name, &c.members, members_end);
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
        Doc::concat(parts)
    });
    braced(cx, head, inner)
}

/// The member sequence a `class` and an `exception` body share: fields first,
/// with a blank line guaranteed at the field→non-field boundary even when the
/// author glued them together.
fn members_doc(cx: &mut LowerCtx, class_name: &str, members: &[ClassMember], end_pos: u32) -> Doc {
    lower_seq_spaced(
        cx,
        members,
        |m| zero(member_start(m)),
        |cx, m| member_doc(cx, class_name, m),
        end_pos,
        |prev, cur| {
            if matches!(prev, ClassMember::Field(_)) && !matches!(cur, ClassMember::Field(_)) {
                Separation::ForceBlank
            } else {
                Separation::Author
            }
        },
        SeqLevel::Item,
    )
}

/// Lower an `exception` and its members. No `when` groups: they gate on a type
/// parameter, and an exception has none to gate on.
pub fn exception_doc(cx: &mut LowerCtx, e: &ExceptionDecl, body_end: u32) -> Doc {
    let head = exception_head(e);
    populate_decl_field_cols_class(cx, &e.members);
    let inner = cx.indented(|cx| members_doc(cx, &e.name, &e.members, body_end));
    braced(cx, head, inner)
}

/// The `exception Name extends Base : Trait…` head. The implicit `Exception`
/// base stays implicit — the parser injects it where the source wrote no
/// `extends`, and printing it would add a clause the author did not.
fn exception_head(e: &ExceptionDecl) -> Doc {
    let traits = e.traits.spellings();
    DeclHead {
        marker: None,
        keyword: HeadKeyword::Exception,
        name: &e.name,
        generics: &e.generic_params,
        representation: None,
        extends: e.base.as_ref().filter(|base| !is_plain_exception(base)),
        implemented: &traits,
    }
    .render()
}

/// A `when T is A + B { … }` conditional-method group.
///
/// The methods inside it exist on an instantiation only when the gated type
/// parameter satisfies the bounds, so the group is the only thing that says
/// they are conditional: printed as ordinary members — or, as it was, not
/// printed at all — the class means something else.
fn when_doc(cx: &mut LowerCtx, w: &WhenBlock, end_pos: u32) -> Doc {
    let head = Doc::text(format!(
        "when {} is {}",
        w.type_param,
        bound_list(w.bound_list())
    ));
    let items: Vec<StructItem> = w.methods.iter().map(StructItem::Method).collect();
    let inner = cx.indented(|cx| {
        lower_seq(
            cx,
            &items,
            |it| zero(struct_item_start(it)),
            struct_item_doc,
            end_pos,
            SeqLevel::Item,
        )
    });
    braced(cx, head, inner)
}

/// Lower a `struct` — its fields then its methods.
pub fn struct_doc(cx: &mut LowerCtx, s: &StructDecl, body_end: u32) -> Doc {
    populate_decl_field_cols_struct(cx, &s.fields);
    let mut items: Vec<StructItem> = Vec::new();
    for f in &s.fields {
        items.push(StructItem::Field(f));
    }
    for m in &s.methods {
        items.push(StructItem::Method(m));
    }
    let head = DeclHead {
        marker: s.extern_abi,
        keyword: HeadKeyword::Struct,
        name: &s.name,
        generics: &s.generic_params,
        representation: None,
        extends: None,
        implemented: &s.traits,
    }
    .render();
    let inner = cx.indented(|cx| {
        lower_seq_spaced(
            cx,
            &items,
            |it| zero(struct_item_start(it)),
            struct_item_doc,
            body_end,
            |prev, cur| {
                if matches!(prev, StructItem::Field(_)) && matches!(cur, StructItem::Method(_)) {
                    Separation::ForceBlank
                } else {
                    Separation::Author
                }
            },
            SeqLevel::Item,
        )
    });
    braced(cx, head, inner)
}

/// Lower an `enum` and its variants. The head carries the optional
/// representation after `as`, then any trait names after `:`:
/// `enum Flags as i32 : Serialize`.
pub fn enum_doc(cx: &mut LowerCtx, e: &EnumDecl, body_end: u32) -> Doc {
    let head = DeclHead {
        marker: None,
        keyword: HeadKeyword::Enum,
        name: &e.name,
        generics: &[],
        representation: e.backing.as_ref(),
        extends: None,
        implemented: &e.traits,
    }
    .render();
    let mut items: Vec<EnumItem> = e.variants.iter().map(EnumItem::Variant).collect();
    items.extend(e.written_methods().map(EnumItem::Method));
    let inner = cx.indented(|cx| {
        lower_seq_spaced(
            cx,
            &items,
            |it| zero(enum_item_start(it)),
            enum_item_doc,
            body_end,
            |prev, cur| {
                if matches!(prev, EnumItem::Variant(_)) && matches!(cur, EnumItem::Method(_)) {
                    Separation::ForceBlank
                } else {
                    Separation::Author
                }
            },
            SeqLevel::Variant,
        )
    });
    braced(cx, head, inner)
}

/// The `class Name extends Base : TraitA, TraitB` head.
fn class_head(c: &ClassDecl) -> Doc {
    let traits = c.traits.spellings();
    DeclHead {
        marker: c.extern_abi,
        keyword: HeadKeyword::Class,
        name: &c.name,
        generics: &c.generic_params,
        representation: None,
        extends: c.base_class.as_ref(),
        implemented: &traits,
    }
    .render()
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
