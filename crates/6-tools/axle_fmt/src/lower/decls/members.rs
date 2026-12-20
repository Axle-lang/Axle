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
//! `LowerCtx.decl_field_cols` by the two `populate_decl_field_cols_*` passes the body
//! runs before it lowers anything.

use std::mem;

use axle_ast::declaration::{ClassMember, ConstructorDecl, EnumVariant, Mutability, StructField};

use super::annotations::annotation_lines;
use super::function::{function_decl_doc, params_doc, throws_doc};
use crate::comments::leading_block_start;
use crate::doc::Doc;
use crate::files::source::{blank_lines_before, line_start};
use crate::lower::decls::types::{type_str, TypeList};
use crate::lower::exprs::lower_expr;
use crate::lower::layout::braces::attach;
use crate::lower::{lower_block, run_column, LowerCtx};

/// Lower one member of the class `class_name`.
pub(super) fn member_doc(cx: &mut LowerCtx, class_name: &str, m: &ClassMember) -> Doc {
    match m {
        ClassMember::Field(f) => field_doc(cx, f),
        ClassMember::Method(fd) => method_doc(cx, fd),
        ClassMember::Constructor(c) => constructor_doc(cx, class_name, c),
        ClassMember::Destructor(d) => {
            let body = lower_block(cx, &d.body);
            attach(cx, Doc::text("drop()"), body)
        }
    }
}

/// A `Name(params) [! throws]` followed by its body, `Name` being the class's own.
pub(super) fn constructor_doc(cx: &mut LowerCtx, class_name: &str, c: &ConstructorDecl) -> Doc {
    let head = Doc::concat(vec![
        Doc::text(class_name),
        params_doc(&c.params),
        throws_doc(&c.throws),
    ]);
    let body = lower_block(cx, &c.body);
    attach(cx, head, body)
}

/// The text of a field declaration up to (but not including) the ` : ` — its
/// visibility / mutability modifiers and name. The `:`-alignment pass pads
/// this to a shared width across a run of sibling fields.
///
/// The modifiers come out in the order the grammar reads them — `pub`, then
/// `static`, then `const`, then `readonly` — so what is printed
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
    if f.mutability == Mutability::Immutable {
        head.push_str("const ");
    }
    if f.is_readonly {
        head.push_str("readonly ");
    }
    head.push_str(&f.name);
    head
}

/// A field declaration ending in `;`, with its annotations on their own
/// preceding lines. The name part is padded to `cx.decl_field_cols` (when the
/// field is part of an aligned run) so a block of fields lines their `:` —
/// and therefore their types — up.
pub(super) fn field_doc(cx: &mut LowerCtx, f: &StructField) -> Doc {
    // The same door a declaration's annotations go through: a field annotation
    // carries arguments the compiler reads, and the bare name drops them.
    let mut parts = annotation_lines(cx, f.annotations.iter());
    let prefix = field_prefix(f);
    let width = cx
        .decl_field_cols
        .get(&f.span.start())
        .copied()
        .unwrap_or_else(|| prefix.chars().count());
    let mut head = format!("{prefix:<width$} : ");
    head.push_str(&type_str(&f.field_type));
    parts.push(Doc::text(head));
    // A field's default is not decoration: it is what makes the field
    // optional in a brace literal, so dropping it turns every `T { … }`
    // that omitted the field into an E0743.
    if let Some(default) = &f.default {
        parts.push(Doc::text(" = "));
        parts.push(lower_expr(cx, default));
    }
    parts.push(Doc::text(";"));
    Doc::concat(parts)
}

/// Populate `cx.decl_field_cols` for a class body: within each run of fields that
/// are adjacent (no intervening method / constructor / destructor) and
/// unbroken by a blank line, pad every name part to the run's widest so their
/// `:` align. A run shorter than two fields, or whose width spread exceeds
/// `MAX_SPREAD` (`lower/layout/align.rs`), is left at natural width ("within
/// reason").
pub(super) fn populate_decl_field_cols_class(cx: &mut LowerCtx, members: &[ClassMember]) {
    let mut group: Vec<FieldNameWidth> = Vec::new();
    for m in members {
        match m {
            ClassMember::Field(f) => {
                group.push(FieldNameWidth::of(f.span.start(), field_prefix(f)))
            }
            // Anything that is not a field closes the run: a new member kind
            // has to say here whether it does.
            ClassMember::Method(_) | ClassMember::Constructor(_) | ClassMember::Destructor(_) => {
                let g = mem::take(&mut group);
                align_field_group(cx, &g);
            }
        }
    }
    align_field_group(cx, &group);
}

/// As [`populate_decl_field_cols_class`], for a struct's field list (the struct
/// grammar groups fields together, so they form a single contiguous group).
pub(super) fn populate_decl_field_cols_struct(cx: &mut LowerCtx, fields: &[StructField]) {
    let group: Vec<FieldNameWidth> = fields
        .iter()
        .map(|f| FieldNameWidth::of(f.span.start(), field_prefix(f)))
        .collect();
    align_field_group(cx, &group);
}

/// One field of an alignment group: where it starts in the source and how wide
/// its name part is.
struct FieldNameWidth {
    /// Offset of the field's first byte, the key into `decl_field_cols`.
    start: u32,
    /// Characters in the name part that precedes the `:`.
    width: usize,
}

impl FieldNameWidth {
    fn of(start: u32, name_part: String) -> Self {
        Self {
            start,
            width: name_part.chars().count(),
        }
    }
}

/// Split a contiguous field group into runs and align each.
///
/// A run ends at the first field the author separated — a blank line, or a
/// leading comment / annotation block above it. The documented field is its
/// own unit: the sequencer puts a blank line above its doc comment, so a run
/// that crossed it would align the same file differently before and after
/// that blank exists, and formatting would stop being a fixed point.
fn align_field_group(cx: &mut LowerCtx, group: &[FieldNameWidth]) {
    let mut i = 0;
    while i < group.len() {
        let mut j = i + 1;
        while j < group.len() && !field_opens_a_run(cx, group[j].start) {
            j += 1;
        }
        let widths: Vec<usize> = group[i..j].iter().map(|field| field.width).collect();
        if let Some(col) = run_column(&widths) {
            for field in &group[i..j] {
                cx.decl_field_cols.insert(field.start, col);
            }
        }
        i = j;
    }
}

/// Whether the field beginning at `pos` is separated from the field above it
/// — by a blank line, or by a leading comment / annotation block the author
/// wrote directly above it.
fn field_opens_a_run(cx: &LowerCtx, pos: u32) -> bool {
    let lead = leading_block_start(cx.src, pos);
    match line_start(cx.src, pos) {
        Some(line) => lead < line || blank_lines_before(cx.src, lead, 1) > 0,
        // A position off the text is no run to continue.
        None => true,
    }
}

/// An enum variant, terminated by `,`.
pub(super) fn variant_doc(cx: &mut LowerCtx, v: &EnumVariant) -> Doc {
    let mut head = v.name.clone();
    if !v.fields.is_empty() {
        head.push_str(&format!("({})", v.fields.comma_separated()));
    }
    let mut parts = vec![Doc::text(head)];
    if let Some(disc) = &v.discriminant {
        parts.push(Doc::text(" = "));
        parts.push(lower_expr(cx, disc));
    }
    parts.push(Doc::text(","));
    Doc::concat(parts)
}

/// A struct member — a field or a method — addressed for the sequencer.
pub(super) enum StructItem<'a> {
    Field(&'a StructField),
    Method(&'a axle_ast::declaration::FunctionDecl),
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
pub(super) fn method_doc(cx: &mut LowerCtx, fd: &axle_ast::declaration::FunctionDecl) -> Doc {
    let mut parts = annotation_lines(cx, fd.annotations.iter());
    if let Some(marker) = fd.visibility.marker() {
        parts.push(Doc::text(format!("{marker} ")));
    }
    parts.push(function_decl_doc(cx, fd));
    Doc::concat(parts)
}

/// An enum body item — a variant or an inherent method.
///
/// An enum carries methods the way a struct does, and the body sequence has
/// to see both: walking the variants alone prints a body the author never
/// wrote and drops every method in it.
pub(super) enum EnumItem<'a> {
    Variant(&'a EnumVariant),
    Method(&'a axle_ast::declaration::FunctionDecl),
}

/// Lower one enum body item.
pub(super) fn enum_item_doc(cx: &mut LowerCtx, it: &EnumItem) -> Doc {
    match it {
        EnumItem::Variant(v) => variant_doc(cx, v),
        EnumItem::Method(m) => method_doc(cx, m),
    }
}
