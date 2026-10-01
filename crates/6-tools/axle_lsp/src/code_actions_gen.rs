//! Context-driven generative quick fixes — offered from the cursor
//! position, independent of any diagnostic.
//!
//! Three constructs are recognised from the HIR under the cursor:
//!
//! - **Fill function arguments** — on a free-function call carrying fewer
//!   arguments than the callee declares, insert the missing parameter names
//!   as placeholders just inside the closing paren.
//! - **Generate constructor** — on a class / struct header that has fields
//!   but no `constructor`, insert one that takes and assigns every field.
//! - **Implement trait methods** — on a class header whose declared
//!   traits require methods the class does not yet define, insert a stub
//!   for each missing method.
//!
//! Each action builds a single insertion `TextEdit`; an edit is offered only
//! when its position and text are recovered in full, so an action never
//! corrupts the source.

use std::collections::{HashMap, HashSet};
use std::iter;

use tower_lsp::lsp_types::{
    CodeAction, CodeActionKind, CodeActionOrCommand, CodeActionParams, TextEdit, Url, WorkspaceEdit,
};

use axle_diagnostics::{SourceId, SourceMap, Span};
use axle_hir::{naming, HirCallTarget, HirExprKind, HirField, HirProgram, HirTypeDef, TypeId};

use axle_lexer::Token;

use crate::analysis::Analysis;
use crate::document::Document;
use crate::{conversions, goto, render, type_refs};

/// Quick fixes derived from the cursor's HIR context (no diagnostic needed).
pub fn context_actions(doc: &Document, params: &CodeActionParams) -> Vec<CodeActionOrCommand> {
    // These actions recognise a construct from the HIR under the cursor, so
    // they read the current analysis only — a stale last-good HIR would
    // resolve the cursor's offset against a rope it never measured.
    let Some((report, analysis)) = doc.current_analysis() else {
        return Vec::new();
    };
    let Some(offset) = conversions::position_to_offset(&doc.rope, params.range.start) else {
        return Vec::new();
    };
    let uri = &params.text_document.uri;
    let doc_text = doc.rope.to_string();
    let mut out = Vec::new();

    fill_arguments(
        analysis,
        &report.source_map,
        report.source_id,
        offset,
        uri,
        &mut out,
    );
    type_member_actions(
        analysis,
        &report.source_map,
        report.source_id,
        &doc_text,
        offset,
        uri,
        &mut out,
    );
    out
}

/// Offer the type-scoped actions (constructor / trait stubs) when the
/// cursor sits on a class / struct *header* — between the declaration keyword
/// and its opening brace, in the active file — so a mere `: T` annotation use
/// doesn't trigger it.
#[allow(clippy::too_many_arguments)]
fn type_member_actions(
    analysis: &Analysis,
    source_map: &SourceMap,
    source_id: SourceId,
    doc_text: &str,
    offset: u32,
    uri: &Url,
    out: &mut Vec<CodeActionOrCommand>,
) {
    let Some(word) = word_at(doc_text, offset) else {
        return;
    };
    let Some(tid) = type_refs::type_by_name(&analysis.hir, &word) else {
        return;
    };
    let Some(decl) = analysis.hir.type_def_span(tid) else {
        return;
    };
    // The header guard compares byte offsets, so the declaration must live in
    // the active file (whose coordinates `offset` is keyed to).
    if decl.source() != source_id {
        return;
    }
    let Some(body) = class_body(source_map, decl) else {
        return;
    };
    if offset < decl.start() || offset > body.header_brace {
        return;
    }
    generate_constructor(&analysis.hir, source_map, tid, &body, uri, out);
    implement_methods(&analysis.hir, source_map, tid, &body, uri, out);
}

/// Insert the missing trailing arguments of a free-function call. Method and
/// constructor calls are out of scope — their receiver / synthetic `self`
/// blurs the arg-to-parameter count this relies on.
fn fill_arguments(
    analysis: &Analysis,
    source_map: &SourceMap,
    source_id: SourceId,
    offset: u32,
    uri: &Url,
    out: &mut Vec<CodeActionOrCommand>,
) {
    let Some(node) = analysis.span_index.smallest_enclosing(source_id, offset) else {
        return;
    };
    let Some((expr, _)) = goto::find_expr_with_fn(&analysis.hir, node) else {
        return;
    };
    let HirExprKind::Call(call) = &expr.kind else {
        return;
    };
    let Some(fid) = (match call.target {
        HirCallTarget::Function(fid) => Some(fid),
        _ => None,
    }) else {
        return;
    };
    let Some(f) = analysis.hir.functions.get(fid.0 as usize) else {
        return;
    };
    let names = render::param_names(&analysis.hir, f);
    let have = call.args.len();
    if names.len() <= have {
        return;
    }
    let Some(at) = close_paren_offset(source_map, expr.span) else {
        return;
    };
    let lead = if have == 0 { "" } else { ", " };
    let text = format!("{lead}{}", names[have..].join(", "));
    if let Some(edit) = insert_edit(source_map, expr.span.source(), at, text, uri) {
        out.push(action("Fill function arguments", edit));
    }
}

/// Insert a `constructor` initialising every field, when the type has fields
/// and declares none.
fn generate_constructor(
    hir: &HirProgram,
    source_map: &SourceMap,
    tid: TypeId,
    body: &ClassBody,
    uri: &Url,
    out: &mut Vec<CodeActionOrCommand>,
) {
    if body.has_ctor {
        return;
    }
    let fields = type_fields(hir, tid);
    if fields.is_empty() {
        return;
    }
    let params = fields
        .iter()
        .map(|f| format!("{} : {}", f.name, render::render_type(hir, &f.ty)))
        .collect::<Vec<_>>()
        .join(", ");
    let assigns = fields
        .iter()
        .map(|f| format!("        self.{} = {};", f.name, f.name))
        .collect::<Vec<_>>()
        .join("\n");
    let text = format!("\n    constructor({params}) {{\n{assigns}\n    }}\n");
    if let Some(edit) = insert_edit(source_map, body.source, body.insert_at, text, uri) {
        out.push(action("Generate constructor", edit));
    }
}

/// Insert a stub for every trait method the class declares it implements
/// but does not yet define.
fn implement_methods(
    hir: &HirProgram,
    source_map: &SourceMap,
    tid: TypeId,
    body: &ClassBody,
    uri: &Url,
    out: &mut Vec<CodeActionOrCommand>,
) {
    let Some((
        _,
        HirTypeDef::Class {
            traits, methods, ..
        },
    )) = hir.types.get(tid.0 as usize)
    else {
        return;
    };
    let existing: HashSet<&str> = methods
        .iter()
        .filter_map(|m| hir.functions.get(m.0 as usize))
        .map(|f| short_name(&f.name))
        .collect();

    let mut stubs = String::new();
    for iface in traits {
        let Some((_, HirTypeDef::Trait { methods: req, .. })) = hir.types.get(iface.0 as usize)
        else {
            continue;
        };
        for m in req {
            if existing.contains(m.name.as_str()) {
                continue;
            }
            // Every trait instance method declares an explicit `self`
            // receiver; the generated stub leads with `self` (read-only — an
            // empty body mutates nothing) followed by the contract's user
            // params (the receiver was already stripped from `m.params`).
            let params = iter::once("self".to_string())
                .chain(
                    m.params
                        .iter()
                        .filter(|p| p.name != naming::SELF_PARAM_NAME)
                        .map(|p| format!("{} : {}", p.name, render::render_type(hir, &p.ty))),
                )
                .collect::<Vec<_>>()
                .join(", ");
            let ret = render::render_type(hir, &m.return_type);
            stubs.push_str(&format!(
                "\n    fn {}({params}) : {ret} {{\n    }}\n",
                m.name
            ));
        }
    }
    if stubs.is_empty() {
        return;
    }
    if let Some(edit) = insert_edit(source_map, body.source, body.insert_at, stubs, uri) {
        out.push(action("Implement trait methods", edit));
    }
}

/// The declared fields of a class / struct, empty for the field-less shapes.
fn type_fields(hir: &HirProgram, tid: TypeId) -> &[HirField] {
    match hir.types.get(tid.0 as usize) {
        Some((_, HirTypeDef::Class { fields, .. }))
        | Some((_, HirTypeDef::Exception { fields, .. }))
        | Some((_, HirTypeDef::Struct { fields, .. })) => fields,
        _ => &[],
    }
}

/// The opening brace of a type body and whether it already holds a
/// `constructor`. Recovered by lexing forward from the declaration head and
/// tracking brace depth, so string / char content can't fool the scan.
struct ClassBody {
    source: SourceId,
    /// Byte offset of the opening `{` — the upper bound of the header guard.
    header_brace: u32,
    /// Byte offset just past the opening `{` — where members are inserted.
    insert_at: u32,
    has_ctor: bool,
}

fn class_body(source_map: &SourceMap, decl: Span) -> Option<ClassBody> {
    let file = source_map.file(decl.source())?;
    let start = decl.start() as usize;
    let slice = file.text.get(start..)?;
    let toks = axle_lexer::tokenize(slice).ok()?;
    let mut depth = 0i32;
    let mut brace: Option<(u32, u32)> = None;
    let mut has_ctor = false;
    for t in &toks {
        match &t.token {
            Token::LBrace => {
                if brace.is_none() {
                    brace = Some((start as u32 + t.span.start(), start as u32 + t.span.end()));
                }
                depth += 1;
            }
            Token::RBrace => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            Token::Constructor if brace.is_some() => has_ctor = true,
            _ => {}
        }
    }
    let (header_brace, insert_at) = brace?;
    Some(ClassBody {
        source: decl.source(),
        header_brace,
        insert_at,
        has_ctor,
    })
}

/// Byte offset of the call's closing paren — the last `)` token inside the
/// call's span, the insertion point for trailing arguments.
fn close_paren_offset(source_map: &SourceMap, call: Span) -> Option<u32> {
    let file = source_map.file(call.source())?;
    let (s, e) = (call.start() as usize, call.end() as usize);
    let slice = file.text.get(s..e)?;
    let toks = axle_lexer::tokenize(slice).ok()?;
    toks.iter()
        .rev()
        .find(|t| matches!(t.token, Token::RParen))
        .map(|t| s as u32 + t.span.start())
}

/// The identifier word covering `offset`, scanning the surrounding source.
/// `None` when the cursor is not on an identifier.
fn word_at(text: &str, offset: u32) -> Option<String> {
    let bytes = text.as_bytes();
    let len = bytes.len() as u32;
    if offset > len {
        return None;
    }
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut start = offset;
    while start > 0 && is_word(bytes[(start - 1) as usize]) {
        start -= 1;
    }
    let mut end = offset;
    while end < len && is_word(bytes[end as usize]) {
        end += 1;
    }
    if start == end {
        return None;
    }
    let word = &text[start as usize..end as usize];
    let first = word.chars().next()?;
    (first.is_ascii_alphabetic() || first == '_').then(|| word.to_string())
}

/// The bare final segment of a possibly-qualified name (`inc` of `C::inc`).
fn short_name(name: &str) -> &str {
    name.rsplit([':', '.']).next().unwrap_or(name)
}

/// Build a single-insertion `WorkspaceEdit` at byte offset `at` in `source`,
/// resolving the edit's file URI from the source map.
fn insert_edit(
    source_map: &SourceMap,
    source: SourceId,
    at: u32,
    text: String,
    fallback_uri: &Url,
) -> Option<WorkspaceEdit> {
    let span = Span::with_source(source, at, at);
    let range = conversions::to_tower_range(source_map.span_to_lsp_range(span)?);
    let uri =
        conversions::uri_for_source(source_map, source).unwrap_or_else(|| fallback_uri.clone());
    let mut changes = HashMap::new();
    changes.insert(
        uri,
        vec![TextEdit {
            range,
            new_text: text,
        }],
    );
    Some(WorkspaceEdit {
        changes: Some(changes),
        document_changes: None,
        change_annotations: None,
    })
}

/// Wrap an insertion edit in a `REFACTOR` code action with `title`.
fn action(title: &str, edit: WorkspaceEdit) -> CodeActionOrCommand {
    CodeActionOrCommand::CodeAction(CodeAction {
        title: title.to_string(),
        kind: Some(CodeActionKind::REFACTOR),
        diagnostics: None,
        edit: Some(edit),
        command: None,
        is_preferred: None,
        disabled: None,
        data: None,
    })
}
