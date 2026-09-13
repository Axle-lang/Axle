//! What one member of an aggregate looks like.
//!
//! A field, a method, a constructor, a destructor, an enum variant — the
//! pieces a `class` / `struct` / `enum` body is a sequence of. Separate from
//! the bodies themselves because it answers a different question: they decide
//! what encloses a run of members and where it breaks, this decides what one
//! member reads as.
//!
//! Entry: the lowering context and one member. Exit: its `Doc`, plus the
//! `:`-alignment column a run of sibling fields shares, left in
//! `LowerCtx.field_align` by the two `populate_field_align_*` passes the body
//! runs before it lowers anything.

use std::mem;

use axle_ast::{ClassMember, ConstructorDecl, EnumVariant, Mutability, StructField};

use crate::doc::{concat, text, Doc};
use crate::lower::decls::{annotation_doc, function_decl_doc, params_doc, throws_doc};
use crate::lower::exprs::lower_expr;
use crate::lower::types::type_str;
use crate::lower::{blank_lines_before, lower_block, LowerCtx, ALIGN_MAX_SPREAD};

/// Lower one class member.
pub(super) fn member_doc(cx: &mut LowerCtx, m: &ClassMember) -> Doc {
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
pub(super) fn constructor_doc(cx: &mut LowerCtx, c: &ConstructorDecl) -> Doc {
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
///
/// The modifiers come out in the order the grammar reads them — `pub`, then
/// `static`, then `const`, then `readonly` / `volatile` — so what is printed
/// re-parses as the same field. `static` is the one that changes what the
/// field *is*: dropped, a class-level constant becomes a per-instance slot,
/// and every `Class::FIELD` that named it stops resolving.
pub(super) fn field_prefix(f: &StructField) -> String {
    let mut head = String::new();
    if let Some(marker) = f.visibility.marker() {
        head.push_str(marker);
        head.push(' ');
    }
    if f.is_static {
        head.push_str("static ");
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
pub(super) fn field_doc(cx: &mut LowerCtx, f: &StructField) -> Doc {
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
pub(super) fn populate_field_align_class(cx: &mut LowerCtx, members: &[ClassMember]) {
    let mut group: Vec<(u32, usize)> = Vec::new();
    for m in members {
        match m {
            ClassMember::Field(f) => group.push((f.span.start(), field_prefix(f).chars().count())),
            _ => {
                let g = mem::take(&mut group);
                align_field_group(cx, &g);
            }
        }
    }
    align_field_group(cx, &group);
}

/// As [`populate_field_align_class`], for a struct's field list (the struct
/// grammar groups fields together, so they form a single contiguous group).
pub(super) fn populate_field_align_struct(cx: &mut LowerCtx, fields: &[StructField]) {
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
pub(super) fn variant_doc(cx: &mut LowerCtx, v: &EnumVariant) -> Doc {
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
pub(super) enum StructItem<'a> {
    Field(&'a StructField),
    Method(&'a axle_ast::FunctionDecl),
}

/// Lower one struct member.
pub(super) fn struct_item_doc(cx: &mut LowerCtx, it: &StructItem) -> Doc {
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
pub(super) fn method_doc(cx: &mut LowerCtx, fd: &axle_ast::FunctionDecl) -> Doc {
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

/// An enum body item — a variant or an inherent method.
///
/// An enum carries methods the way a struct does, and the body sequence has
/// to see both: walking the variants alone prints a body the author never
/// wrote and drops every method in it.
pub(super) enum EnumItem<'a> {
    Variant(&'a EnumVariant),
    Method(&'a axle_ast::FunctionDecl),
}

/// Lower one enum body item.
pub(super) fn enum_item_doc(cx: &mut LowerCtx, it: &EnumItem) -> Doc {
    match it {
        EnumItem::Variant(v) => variant_doc(cx, v),
        EnumItem::Method(m) => method_doc(cx, m),
    }
}

/// Attach an already-lowered block to `head`, honouring brace placement.
pub(super) fn attach_block(cx: &LowerCtx, head: Doc, body: Doc) -> Doc {
    if cx.cfg.brace_on_same_line {
        concat(vec![head, text(" "), body])
    } else {
        concat(vec![head, Doc::HardLine, body])
    }
}
