//! Where a member begins in the source text.
//!
//! Pipeline role: the aggregate renderers preserve the author's blank lines
//! between members, and the sequencer drains each member's leading trivia
//! ahead of it. Both need the member's *first* byte — its annotation, its
//! modifier or its keyword — and the parser records exactly that on the node
//! (`FunctionDecl::span`, `ConstructorDecl::span`, `DestructorDecl::span`,
//! `StructField::span`). Nothing here reads the source.

use axle_ast::declaration::ClassMember;

use super::members::{EnumItem, StructItem};

/// The source start offset of a struct member.
pub(super) fn struct_item_start(it: &StructItem) -> u32 {
    match it {
        StructItem::Field(f) => f.span.start(),
        StructItem::Method(m) => m.span.start(),
    }
}

/// The source start offset of an enum body item.
pub(super) fn enum_item_start(it: &EnumItem) -> u32 {
    match it {
        EnumItem::Variant(v) => v.span.start(),
        EnumItem::Method(m) => m.span.start(),
    }
}

/// The source start offset of a class member.
pub(super) fn member_start(m: &ClassMember) -> u32 {
    match m {
        ClassMember::Field(f) => f.span.start(),
        ClassMember::Method(fd) => fd.span.start(),
        ClassMember::Constructor(c) => c.span.start(),
        ClassMember::Destructor(d) => d.span.start(),
    }
}
