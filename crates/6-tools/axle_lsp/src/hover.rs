//! `textDocument/hover` handler.
//!
//! Resolves the cursor to a [`HirNodeId`] via
//! [`SpanIndex::smallest_enclosing`], then walks the HIR to locate
//! the matching [`HirExpr`] and render its type as a markdown block.
//!
//! Only expressions surface — statement nodes don't carry a node id
//! (see `span_index.rs`), and the enclosing expression always
//! reaches the cursor for a well-formed file.

mod arguments;
mod kinds;

use crate::analysis::Analysis;
use crate::conversions::position_to_offset;
use crate::document::Document;
use crate::hover_docs::{stdlib_doc, type_doc, user_doc, user_type_doc, DocCtx};
use axle_diagnostics::{SourceId, Span};
use axle_hir::{HirExpr, HirExprKind, HirProgram, HirType, HirTypeDef};
use tower_lsp::lsp_types::{Hover, HoverContents, MarkupContent, MarkupKind, Position};

/// Compute the hover payload for `position` in `doc`.
pub fn hover_at(doc: &Document, position: Position) -> Option<Hover> {
    let report = doc.report.as_ref()?;
    let offset = position_to_offset(&doc.rope, position)?;
    let (source, comments) = doc.doc_comments();
    // Doc-resolution context: the active file's cached scan plus the
    // compilation-unit source map, so a symbol's docs resolve from its own
    // file whether that's this one or a sibling.
    let ctx = DocCtx {
        active: report.source_id,
        src_text: source,
        comments,
        source_map: &report.source_map,
    };
    // While the file is mid-edit it often doesn't compile, so the current
    // report carries no analysis — fall back to the last good one (the
    // same best-effort the completion path uses) so hover keeps working
    // on the unchanged regions instead of going blank on every keystroke.
    let analysis = report
        .analysis
        .as_ref()
        .or(doc.last_good_analysis.as_ref())?;

    // 0. An operator under the cursor (`??`, `as`, `..`, `>>>`, …). Its
    //    construct doc beats the enclosing expression — punctuation has no
    //    useful value hover, and the operands already show their types.
    let keyword = crate::hover_keyword::resolve(doc, offset);
    if let Some(k) = &keyword {
        if k.is_operator {
            return Some(k.hover.clone());
        }
    }

    // 1. Expression under the cursor — the common case.
    if let Some(node) = analysis
        .span_index
        .smallest_enclosing(report.source_id, offset)
    {
        if let Some((expr, enclosing)) = crate::goto::find_expr_with_fn(&analysis.hir, node) {
            // Documentation for the declaration the cursor's expression
            // refers to: a user declaration in this document, or a stdlib
            // symbol from the embedded metadata.
            let doc_md = user_doc(&expr, &analysis.hir, &ctx)
                .or_else(|| stdlib_doc(&expr, &analysis.hir))
                // Fallback: hovering a value (variable / parameter / field)
                // whose type is a class/trait/struct/enum surfaces that
                // type's axle-doc — first a user declaration (this file or a
                // sibling), then an imported (stdlib) one.
                .or_else(|| user_type_doc(&expr.ty, &analysis.hir, &ctx))
                .or_else(|| type_doc(&expr.ty, &analysis.hir));
            // How the compiler treats a local / parameter (tier, ownership,
            // mutation, slot), read off sema's stamps in the enclosing fn.
            let memory_md = enclosing.and_then(|f| crate::memory::describe(&expr.kind, f));
            // The parameter this expression fills, when it is a call
            // argument — what the callee expects in this slot.
            let param_md = arguments::expected_param_block(
                &doc.rope,
                &analysis.hir,
                report.source_id,
                offset,
                source,
                comments,
            );
            if arguments::is_pure_literal(&expr.kind) {
                // A literal carries no value beyond its type. As an
                // argument the expected-parameter block replaces it;
                // otherwise, with no memory note and no doc, it earns no
                // hover at all.
                if let Some(block) = param_md {
                    return Some(markup(block));
                }
                if memory_md.is_none() && doc_md.is_none() {
                    return None;
                }
            }
            let mut hover = render_hover(&expr, analysis, memory_md, doc_md);
            if let Some(block) = param_md {
                append_section(&mut hover, &block);
            }
            return Some(hover);
        }
    }

    // 2. Declaration identifier under the cursor — a binding / type name
    //    carries no expression node, so resolve it by declaration span.
    if let Some(h) = hover_declaration(&analysis.hir, offset, &ctx) {
        return Some(h);
    }

    // 3. A word keyword carries no HIR node (`own`, `defer`, `fn`, `static`,
    //    …) — fall back to its construct doc.
    keyword.map(|k| k.hover)
}

/// Hover for a declaration identifier (a binding / type name), which has
/// no `HirExpr` node in the span index — matched against the declaration
/// spans sema stamps.
fn hover_declaration(hir: &HirProgram, offset: u32, ctx: &DocCtx) -> Option<Hover> {
    let source = ctx.active;
    // Local / parameter declarations, scoped to their function. Memory
    // behaviour is most useful right here, at the `let` / parameter.
    for f in &hir.functions {
        for p in &f.params {
            if span_contains(p.span, source, offset) {
                let mem = crate::memory::describe(&HirExprKind::Param(p.id), f);
                return Some(binding_hover(hir, &p.ty, "parameter", mem, ctx));
            }
        }
        for l in &f.locals {
            if span_contains(l.span, source, offset) {
                let mem = crate::memory::describe(&HirExprKind::Local(l.id), f);
                return Some(binding_hover(hir, &l.ty, "local binding", mem, ctx));
            }
        }
    }
    // A type declaration head (`class Foo` / `trait T` / `struct S` /
    // `enum E`) — show the type kind + its axle-doc. The stamped span
    // covers the leading keyword, so accept the cursor anywhere from it
    // through the trailing name token (located in the source) — the user
    // most often hovers the name, not the keyword.
    for (id, def) in &hir.types {
        let Some(span) = hir.type_def_span(*id) else {
            continue;
        };
        if span.source() != source {
            continue;
        }
        let name = crate::render::type_name(hir, *id).unwrap_or_default();
        let head_end = head_through_name(ctx.src_text, span, &name);
        if offset < span.start() || offset >= head_end {
            continue;
        }
        let kind = match def {
            HirTypeDef::Class { .. } => "class",
            HirTypeDef::Exception { .. } => "exception",
            HirTypeDef::Trait { .. } => "trait",
            HirTypeDef::Struct { .. } => "struct",
            HirTypeDef::Enum { .. } => "enum",
            HirTypeDef::Alias { .. } => "type alias",
        };
        let mut value = format!("```axle\n{kind} {name}\n```");
        // A type-decl head is filtered to the active file above, so its doc
        // comes from the cached scan.
        if let Some(md) = ctx.comments.markdown_for(ctx.src_text, span.start()) {
            value.push_str("\n\n---\n\n");
            value.push_str(&md);
        }
        return Some(markup(value));
    }

    // A field or enum-variant name — declared inside a type, with its own
    // span but no HIR expression node.
    hover_member(hir, offset, ctx)
}

/// Hover for a field declaration (`x : T`) or an enum-variant declaration
/// (`Red = 0`) — matched against the member spans sema stamps on each type.
fn hover_member(hir: &HirProgram, offset: u32, ctx: &DocCtx) -> Option<Hover> {
    let source = ctx.active;
    for (_, def) in &hir.types {
        match def {
            HirTypeDef::Class { fields, .. }
            | HirTypeDef::Exception { fields, .. }
            | HirTypeDef::Struct { fields, .. } => {
                for f in fields {
                    if span_contains(f.span, source, offset) {
                        let mut value = format!(
                            "```axle\n{} : {}\n```\n\n*field*",
                            f.name,
                            crate::render::render_type(hir, &f.ty)
                        );
                        if let Some(md) =
                            user_type_doc(&f.ty, hir, ctx).or_else(|| type_doc(&f.ty, hir))
                        {
                            value.push_str("\n\n---\n\n");
                            value.push_str(&md);
                        }
                        return Some(markup(value));
                    }
                }
            }
            HirTypeDef::Enum { variants, .. } => {
                for v in variants {
                    if span_contains(v.span, source, offset) {
                        return Some(markup(format!(
                            "```axle\n{} = {}\n```\n\n*enum variant*",
                            v.name, v.discriminant
                        )));
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// End offset of a type-declaration head — the keyword span extended
/// through the name token that follows it in the source (`class Point` →
/// past `Point`). Falls back to the keyword-span end when the name can't
/// be located right after it.
fn head_through_name(src_text: &str, kw_span: Span, name: &str) -> u32 {
    let kw_end = kw_span.end() as usize;
    if name.is_empty() || kw_end > src_text.len() {
        return kw_span.end();
    }
    // The name appears within the few characters after the keyword
    // (`class`/`trait`/… + whitespace). Bound the search so a later
    // same-named token elsewhere can't widen the head past its line.
    let window_end = (kw_end + name.len() + 8).min(src_text.len());
    match src_text.get(kw_end..window_end).and_then(|w| w.find(name)) {
        Some(rel) => (kw_end + rel + name.len()) as u32,
        None => kw_span.end(),
    }
}

/// Hover body for a binding declaration: type + kind + memory behaviour.
fn binding_hover(
    hir: &HirProgram,
    ty: &HirType,
    kind: &str,
    memory_md: Option<String>,
    ctx: &DocCtx,
) -> Hover {
    let mut value = format!(
        "```axle\n{}\n```\n\n*{}*",
        crate::render::render_type(hir, ty),
        kind
    );
    // The axle-doc of the binding's type — a user class/trait/struct/enum
    // (this file or a sibling), else an imported (stdlib) class — comes
    // first so hovering the `let` / parameter leads with the type's docs.
    if let Some(md) = user_type_doc(ty, hir, ctx).or_else(|| type_doc(ty, hir)) {
        value.push_str("\n\n---\n\n");
        value.push_str(&md);
    }
    // The compiler's memory behaviour is the supporting detail — last.
    if let Some(md) = memory_md {
        value.push_str("\n\n---\n\n");
        value.push_str(&md);
    }
    markup(value)
}

fn markup(value: String) -> Hover {
    Hover {
        contents: HoverContents::Markup(MarkupContent {
            kind: MarkupKind::Markdown,
            value,
        }),
        range: None,
    }
}

/// Append `section` to a Markdown hover under a horizontal-rule divider,
/// keeping it visually subordinate to the value's own hover above it.
fn append_section(hover: &mut Hover, section: &str) {
    if let HoverContents::Markup(m) = &mut hover.contents {
        m.value.push_str("\n\n---\n\n");
        m.value.push_str(section);
    }
}

fn span_contains(span: Span, source: SourceId, offset: u32) -> bool {
    span.source() == source && span.start() <= offset && offset < span.end()
}

fn render_hover(
    expr: &HirExpr,
    analysis: &Analysis,
    memory_md: Option<String>,
    doc_md: Option<String>,
) -> Hover {
    let hir = &analysis.hir;
    // The code fence carries the single most informative line: a callee's
    // full signature for a call, otherwise the expression's type.
    let signature = callable_signature(expr, hir);
    let code = signature
        .clone()
        .unwrap_or_else(|| crate::render::render_type(hir, &expr.ty));
    let mut value = format!("```axle\n{code}\n```");
    // A subtle role line — only when the fence isn't already a signature
    // (which names the callable itself). Italic keeps it subordinate.
    if signature.is_none() {
        value.push_str(&format!("\n\n*{}*", kinds::describe_kind(&expr.kind, hir)));
    }
    // The axle-doc of the symbol / its type comes first — it's the primary
    // explanation. The compiler's memory behaviour is a supporting detail,
    // so it sits at the very bottom under its own divider.
    if let Some(md) = doc_md {
        value.push_str("\n\n---\n\n");
        value.push_str(&md);
    }
    if let Some(md) = memory_md {
        value.push_str("\n\n---\n\n");
        value.push_str(&md);
    }
    markup(value)
}

/// The full signature of the callee of a call expression
/// (`fn name(p: T, …) : R ! E`), or `None` for any non-call — so a hover
/// on a call shows *what it invokes*, not merely its return type.
fn callable_signature(expr: &HirExpr, hir: &HirProgram) -> Option<String> {
    let HirExprKind::Call(call) = &expr.kind else {
        return None;
    };
    use axle_hir::HirCallTarget;
    let f = match &call.target {
        HirCallTarget::Function(id) => hir.functions.get(id.0 as usize)?,
        HirCallTarget::Method { class, method } => hir.resolve_method(*class, *method)?,
        _ => return None,
    };
    Some(crate::render::function_signature(hir, f))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::analyze_once;

    /// Byte offset → LSP `Position`. Every sample below is plain ASCII, so
    /// a byte offset is also a valid UTF-16 code-unit column within its
    /// line — no need to route through `column_utf16_to_bytes`.
    fn position_at(source: &str, offset: usize) -> Position {
        let before = &source[..offset];
        let line = before.matches('\n').count() as u32;
        let line_start = before.rfind('\n').map(|i| i + 1).unwrap_or(0);
        Position::new(line, (offset - line_start) as u32)
    }

    fn hover_markdown(hover: &Hover) -> &str {
        match &hover.contents {
            HoverContents::Markup(m) => &m.value,
            _ => panic!("expected a markdown hover payload"),
        }
    }

    fn doc_with_analysis(source: &str, path: &str) -> Document {
        let mut doc = Document::new(source, 1);
        doc.report = Some(analyze_once(source, path));
        doc
    }

    /// `Async::all(futures)`, stored rather than awaited (the storability
    /// surface — see `await_all_stored_future.axle`), is a bare
    /// `HirExprKind::JoinCreate` with no wrapping `Await`: hovering it must
    /// describe it as a join, transcoding `hover::kinds::describe_kind`'s
    /// `JoinCreate` arm rather than falling through to the array/call hover.
    #[test]
    fn test_hover_at_async_all_stored_describes_join_of_futures() {
        let source = "\
async fn worker(x : i32) : i32 {
    await Async::sleep(1);
    return x + 1;
}

fn main() : i32 {
    let futures : Future<i32>[] = [ worker(10), worker(20) ];
    let f : Future<i32[]> = Async::all(futures);
    return 0;
}
";
        let doc = doc_with_analysis(source, "async_all_stored.axle");
        let offset = source
            .find("Async::all(futures)")
            .expect("sample must call Async::all")
            + 1;
        let hover = hover_at(&doc, position_at(source, offset))
            .expect("hover must resolve over `Async::all(...)`");
        let text = hover_markdown(&hover);
        assert!(
            text.contains("join of futures"),
            "expected the JoinCreate role line, got: {text}"
        );
    }

    /// `await Async::all(list)` — the facade spelling wrapped in an
    /// explicit `await` (see `await_all_facade.axle`). Unlike the `await
    /// all` sugar (see the next test), the inner call's own span is
    /// strictly narrower than the wrapping `Await`'s, so hovering inside
    /// `Async::all(list)` reaches the nested `JoinCreate` node.
    #[test]
    fn test_hover_at_async_all_facade_awaited_describes_join_of_futures() {
        let source = "\
async fn worker(x : i32) : i32 {
    await Async::sleep(1);
    return x * 2;
}

async fn run() : i32 {
    let list : Future<i32>[] = [ worker(3), worker(4) ];
    let results : i32[] = await Async::all(list);
    return results[0] + results[1];
}
";
        let doc = doc_with_analysis(source, "async_all_facade_awaited.axle");
        let offset = source
            .find("Async::all(list)")
            .expect("sample must call Async::all")
            + 1;
        let hover = hover_at(&doc, position_at(source, offset))
            .expect("hover must resolve over `Async::all(...)`");
        let text = hover_markdown(&hover);
        assert!(
            text.contains("join of futures"),
            "expected the JoinCreate role line, got: {text}"
        );
    }

    /// KNOWN GAP (tracked in `.claude/roadmap/lsp-roadmap.md`): `await all
    /// futures` — the language sugar (see `await_all_basic.axle`) —
    /// builds its wrapping `Await` and inner `JoinCreate` (plus its
    /// internal single-spread `ArrayConcat`) from the very same `Span`
    /// (`hir_builder::expr::dispatch::concurrency::await_all_expr` and
    /// `calls::async_call::build_join_create` both thread the sugar's own
    /// `expr.span` straight through). `SpanIndex::smallest_enclosing`
    /// breaks a same-span tie in favour of whichever node its DFS records
    /// first, which is always the outer node (`visit_expr` records itself
    /// before descending into its children) — so hovering anywhere in
    /// `await all futures` (short of the operand identifier's own span)
    /// resolves to the outer `Await`, never the nested `JoinCreate`. The
    /// role line therefore reads the generic `*await*`, not `*join of
    /// futures (Async::all)*`. This pins the current, verified behaviour;
    /// fixing it needs sema to stamp `JoinCreate` (and its internal
    /// `ArrayConcat`) with a span distinguishable from the wrapping
    /// `Await`'s — a sema change, out of scope for the LSP transcoder.
    #[test]
    fn test_hover_at_await_all_sugar_currently_resolves_to_await() {
        let source = "\
async fn worker(x : i32) : i32 {
    await Async::sleep(1);
    return x * 10;
}

async fn run() : i32 {
    let results : i32[] = await all [ worker(1), worker(2) ];
    return results[0] + results[1];
}
";
        let doc = doc_with_analysis(source, "await_all_sugar.axle");
        let offset = source.find("all [").expect("sample must use `await all`") + 1;
        let hover = hover_at(&doc, position_at(source, offset))
            .expect("hover must resolve somewhere over `await all futures`");
        let text = hover_markdown(&hover);
        assert!(
            text.contains("*await*") && !text.contains("join of futures"),
            "expected today's same-span tie to still favour the outer `Await`, got: {text}"
        );
    }
}
