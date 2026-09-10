//! `textDocument/signatureHelp` handler.
//!
//! Two paths feed one renderer. The primary path walks the HIR for the
//! innermost `Call` expression whose span contains the cursor and reads
//! its resolved callee. When the cursor sits in a call the parser
//! couldn't form yet — an unterminated `foo(a, ` mid-edit, exactly when
//! the hint is wanted most — the HIR holds no `Call` node, so a lexical
//! fallback ([`lexical`]) scans the rope for the enclosing open `(`, reads
//! the callee before it, and resolves it by name against the
//! names-analysis (the current HIR, or the last good one). A bare name
//! resolves to a free function; a `receiver.method(` resolves the
//! receiver's type by name and finds the method on it; a `Namespace::name(`
//! resolves the user class named by the namespace and finds its static
//! method. Both paths converge on [`help_for_callee`], so the rendered
//! surface is identical.
//!
//! The enclosing-call search is a containment walk: the SpanIndex keys on
//! where an expression *starts*, but a call's `(` sits strictly inside it.

mod export;
mod lexical;
mod trait_method;

use lexical::LexCallee;
use tower_lsp::lsp_types::{
    Documentation, MarkupContent, MarkupKind, ParameterInformation, ParameterLabel, Position,
    SignatureHelp, SignatureInformation,
};

use axle_diagnostics::SourceId;
use axle_hir::{
    walk_hir_expr, walk_hir_program, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction,
    HirProgram, HirVisit,
};

use crate::conversions::position_to_offset;
use crate::document::Document;

pub fn signature_at(doc: &Document, position: Position) -> Option<SignatureHelp> {
    let offset = position_to_offset(&doc.rope, position)?;
    hir_signature(doc, offset).or_else(|| lexical_signature(doc, offset))
}

/// Primary path: the innermost HIR `Call` whose span contains the cursor.
/// Requires offsets that match the current rope, so it only fires when
/// lex + parse are clean (`report.analysis` present and accurate).
fn hir_signature(doc: &Document, offset: u32) -> Option<SignatureHelp> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    let call = find_enclosing_call(&analysis.hir, report.source_id, offset)?;
    let active = active_param_index(&doc.rope, call.start, call.end, offset);
    if let Some(callee) = resolve_callee(&call.call, &analysis.hir) {
        // The callee's doc comment, when it lives in this document — shown as
        // the signature's documentation block, with each `@param` body bound
        // to its parameter slot.
        let (doc_md, param_docs) = callee_docs(doc, report.source_id, callee);
        return Some(help_for_callee(
            callee,
            &analysis.hir,
            active,
            doc_md,
            param_docs,
        ));
    }
    // A trait-method call: the concrete callee is selected at runtime via the
    // vtable, but the contract (params, return type, throws) is known at
    // compile time from the trait definition — render the popup from there.
    if let HirCallTarget::TraitMethod {
        trait_id,
        method_index,
    } = call.call.target
    {
        if let Some(h) =
            trait_method::trait_method_signature_help(&analysis.hir, trait_id, method_index, active)
        {
            return Some(h);
        }
    }
    // A complete call that resolved to a codegen builtin (`Console::println("x")`)
    // has no `HirFunction` body — its signature is recovered from the stdlib
    // metadata export, keyed by the builtin's bare method name.
    if let HirCallTarget::Builtin(id) = call.call.target {
        let export = export::resolve_builtin_export(id)?;
        return Some(export::render_export(export, active));
    }
    // A complete `new StdlibClass(...)` resolves to a `Constructor` target whose
    // synthetic ctor is FFI-named (not `Class::__ctor`), so `resolve_callee`
    // finds no user `HirFunction` — recover the ctor parameter types from the
    // stdlib class export.
    if let HirCallTarget::Constructor(type_id) = &call.call.target {
        if let Some(cls) =
            constructor_class_name(*type_id, &analysis.hir).and_then(export::resolve_stdlib_class)
        {
            return Some(export::render_ctor(cls, active));
        }
    }
    None
}

/// The type name a `Constructor(type_id)` target builds, when `type_id` is a
/// class or exception — used to recover a stdlib ctor signature from the
/// metadata.
fn constructor_class_name(type_id: axle_hir::TypeId, hir: &HirProgram) -> Option<&str> {
    match hir.types.get(type_id.0 as usize)? {
        (_, axle_hir::HirTypeDef::Class { name, .. })
        | (_, axle_hir::HirTypeDef::Exception { name, .. }) => Some(name),
        _ => None,
    }
}

/// Fallback path for an incomplete call the parser couldn't form: scan
/// the rope for the enclosing open `(`, read the callee before it, and
/// resolve it by name. Resolution is tried against the current HIR first,
/// then the last-good one — a `receiver.method(` receiver is often a local
/// in a function body the broken edit dropped from the current analysis,
/// so its declared type survives only in the last-good snapshot. The open
/// paren and active-parameter come purely from the rope, so they stay
/// accurate even when HIR offsets are stale.
fn lexical_signature(doc: &Document, offset: u32) -> Option<SignatureHelp> {
    let paren = lexical::innermost_open_paren(&doc.rope, offset)?;
    let target = lexical::read_callee_before(&doc.rope, paren)?;
    let active = active_param_index(&doc.rope, paren, offset, offset);
    for (hir, is_current) in name_hir_candidates(doc) {
        let Some((callee, is_method)) = resolve_lex_target(&target, hir) else {
            continue;
        };
        // A free callee resolves by name only; its byte offsets are stale
        // mid-edit, so it carries no per-parameter doc. A method callee
        // resolved from the *current* analysis still has valid declaration
        // offsets, so its `@param` docs are recovered the way the HIR path
        // does; resolved from a stale last-good snapshot, the offsets no
        // longer address this rope, so the docs are left off.
        let (doc_md, param_docs) = if is_method && is_current {
            doc.report
                .as_ref()
                .map(|r| callee_docs(doc, r.source_id, callee))
                .unwrap_or((None, Vec::new()))
        } else {
            (None, Vec::new())
        };
        return Some(help_for_callee(callee, hir, active, doc_md, param_docs));
    }
    // No user function resolved the callee. A `Namespace::method(` may name a
    // stdlib static (`Console::println(`) whose signature lives only in the
    // embedded metadata export — render it from there.
    if let LexCallee::Scoped { namespace, name } = &target {
        let export = export::resolve_stdlib_static_export(namespace, name)?;
        return Some(export::render_export(export, active));
    }
    // A `new StdlibClass(` whose ctor is FFI-named isn't a user function —
    // recover its parameter types from the stdlib class export.
    if let LexCallee::Free {
        name,
        is_ctor: true,
    } = &target
    {
        if let Some(cls) = export::resolve_stdlib_class(name) {
            return Some(export::render_ctor(cls, active));
        }
    }
    None
}

/// Resolve a lexically read callee against `hir`, returning the
/// `HirFunction` and whether it came through the method path (which can
/// carry `@param` docs).
fn resolve_lex_target<'a>(
    target: &LexCallee,
    hir: &'a HirProgram,
) -> Option<(&'a HirFunction, bool)> {
    match target {
        LexCallee::Free { name, is_ctor } => {
            lexical::resolve_callee_by_name(hir, name, *is_ctor).map(|f| (f, false))
        }
        LexCallee::Method { receiver, method } => {
            lexical::resolve_method_callee(hir, receiver, method).map(|f| (f, true))
        }
        // A static callee resolves by namespace + name; like the free path
        // its offsets are treated as stale mid-edit, so no per-parameter doc.
        LexCallee::Scoped { namespace, name } => {
            lexical::resolve_scoped_callee(hir, namespace, name).map(|f| (f, false))
        }
    }
}

/// The HIRs to resolve symbol *names* from, in priority order, each paired
/// with whether it is the *current* analysis (its byte offsets address the
/// live rope). The current analysis comes first; the last-good snapshot
/// follows so a name dropped from a broken edit still resolves.
fn name_hir_candidates(doc: &Document) -> Vec<(&HirProgram, bool)> {
    let mut out = Vec::new();
    if let Some(a) = doc.report.as_ref().and_then(|r| r.analysis.as_ref()) {
        out.push((&a.hir, true));
    }
    if let Some(a) = doc.last_good_analysis.as_ref() {
        out.push((&a.hir, false));
    }
    out
}

/// The callee's documentation and `@param` bodies, recovered from this
/// document's source when the callee is declared in it (`source_id`).
/// Empty for a callee declared elsewhere — its byte offsets don't address
/// this rope, so no doc block can be bound from here.
fn callee_docs(
    doc: &Document,
    source_id: SourceId,
    callee: &HirFunction,
) -> (Option<String>, Vec<(String, String)>) {
    if callee.span.source() != source_id {
        return (None, Vec::new());
    }
    let (src, comments) = doc.doc_comments();
    (
        comments.markdown_for(src, callee.span.start()),
        comments.params_for(src, callee.span.start()),
    )
}

/// Render a [`SignatureHelp`] for `callee`, clamping the raw active
/// index to the last parameter so an over-typed argument list still
/// highlights a valid slot. Shared by both the HIR and lexical paths.
fn help_for_callee(
    callee: &HirFunction,
    hir: &HirProgram,
    active_raw: u32,
    doc_md: Option<String>,
    param_docs: Vec<(String, String)>,
) -> SignatureHelp {
    let labels = crate::render::param_labels(hir, callee);
    let max_param = labels.len().saturating_sub(1) as u32;
    let active = active_raw.min(max_param);
    render(callee, hir, labels, active, doc_md, param_docs)
}

struct CallHit {
    call: HirCallExpr,
    start: u32,
    end: u32,
}

fn find_enclosing_call(hir: &HirProgram, source: SourceId, offset: u32) -> Option<CallHit> {
    let mut finder = CallFinder {
        source,
        offset,
        best: None,
    };
    walk_hir_program(&mut finder, hir);
    finder.best
}

struct CallFinder {
    source: SourceId,
    offset: u32,
    best: Option<CallHit>,
}

impl HirVisit for CallFinder {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if expr.span.source() == self.source
            && expr.span.start() <= self.offset
            && self.offset < expr.span.end()
        {
            if let HirExprKind::Call(call) = &expr.kind {
                let length = expr.span.end() - expr.span.start();
                match &self.best {
                    Some(b) if (b.end - b.start) <= length => {}
                    _ => {
                        self.best = Some(CallHit {
                            call: call.clone(),
                            start: expr.span.start(),
                            end: expr.span.end(),
                        });
                    }
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// Resolve a resolved HIR call's callee to the `HirFunction` whose
/// signature is shown. Shared with the inlay-hint collector so the two
/// surfaces read the same parameter names off one resolution.
pub(crate) fn resolve_callee<'a>(
    call: &HirCallExpr,
    hir: &'a HirProgram,
) -> Option<&'a HirFunction> {
    match &call.target {
        HirCallTarget::Function(id) => hir.functions.get(id.0 as usize),
        HirCallTarget::Constructor(type_id) => {
            // Ctor function name ends with `::__ctor` — search by name.
            let (_, def) = hir.types.get(type_id.0 as usize)?;
            let name = match def {
                axle_hir::HirTypeDef::Class { name, .. }
                | axle_hir::HirTypeDef::Exception { name, .. } => name,
                axle_hir::HirTypeDef::Struct { .. }
                | axle_hir::HirTypeDef::Trait { .. }
                | axle_hir::HirTypeDef::Enum { .. }
                | axle_hir::HirTypeDef::Alias { .. } => return None,
            };
            let ctor_name = format!("{}{}", name, axle_hir::naming::CTOR_SUFFIX);
            hir.functions.iter().find(|f| f.name == ctor_name)
        }
        HirCallTarget::Method { class, method } => {
            let (_, def) = hir.types.get(class.0 as usize)?;
            let methods = match def {
                axle_hir::HirTypeDef::Class { methods, .. }
                | axle_hir::HirTypeDef::Exception { methods, .. } => methods,
                _ => return None,
            };
            // `method` indexes into the class's method list (same
            // shape codegen uses in `resolve_method`) — read the
            // specific callee, not `methods.first()`.
            let fid = methods.get(method.0 as usize).copied()?;
            hir.functions.get(fid.0 as usize)
        }
        // An trait call resolves to a contract signature with no
        // backing `HirFunction` body — no single callee to report here.
        HirCallTarget::TraitMethod { .. } => None,
        HirCallTarget::Builtin(_)
        | HirCallTarget::VectorBuiltin { .. }
        | HirCallTarget::Indirect(_)
        | HirCallTarget::Import(_) => None,
    }
}

/// The innermost call enclosing `offset` with the index of the argument
/// the cursor sits in (by `args[i].span` containment). Between arguments
/// — on a comma or in whitespace — no span contains the cursor, so the
/// rope's active-parameter count decides the slot; that index may address
/// a not-yet-typed trailing slot, so callers clamp it. Shared with hover.
pub(crate) fn enclosing_argument(
    hir: &HirProgram,
    rope: &ropey::Rope,
    source: SourceId,
    offset: u32,
) -> Option<(HirCallExpr, usize)> {
    let hit = find_enclosing_call(hir, source, offset)?;
    let idx = hit
        .call
        .args
        .iter()
        .position(|a| {
            a.span.source() == source && a.span.start() <= offset && offset < a.span.end()
        })
        .unwrap_or_else(|| active_param_index(rope, hit.start, hit.end, offset) as usize);
    Some((hit.call, idx))
}

/// The active parameter index: the number of top-level commas between the
/// call's opening `(` and the cursor. Slices the rope from the call's
/// start to the cursor, tracks bracket depth, and skips string / char
/// literals so a `,` inside an argument's nested call or string doesn't
/// advance the count. Falls back to `0` when no `(` precedes the cursor.
fn active_param_index(rope: &ropey::Rope, call_start: u32, call_end: u32, cursor: u32) -> u32 {
    let end = cursor.min(call_end);
    let (s, e) = (call_start as usize, end as usize);
    if e <= s || e > rope.len_bytes() {
        return 0;
    }
    let text = rope.byte_slice(s..e).to_string();
    let Some(open) = text.find('(') else {
        return 0;
    };
    let mut depth = 0i32;
    let mut commas = 0u32;
    let mut in_str: Option<char> = None;
    let mut chars = text[open + 1..].chars();
    while let Some(c) = chars.next() {
        if let Some(quote) = in_str {
            if c == '\\' {
                chars.next();
            } else if c == quote {
                in_str = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => in_str = Some(c),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            ',' if depth == 0 => commas += 1,
            _ => {}
        }
    }
    commas
}

fn render(
    callee: &HirFunction,
    hir: &HirProgram,
    param_labels: Vec<String>,
    active: u32,
    doc_md: Option<String>,
    param_docs: Vec<(String, String)>,
) -> SignatureHelp {
    let label = crate::render::signature_from_labels(hir, callee, &param_labels);
    // Raw parameter names line up index-for-index with `param_labels`
    // (both skip the synthetic `self`), so a label's `@param` body is the
    // one keyed by the parameter's raw spelling.
    let raw_names = crate::render::param_names(hir, callee);
    let parameters: Vec<ParameterInformation> = param_labels
        .iter()
        .enumerate()
        .map(|(i, p)| ParameterInformation {
            label: ParameterLabel::Simple(p.clone()),
            documentation: raw_names
                .get(i)
                .and_then(|name| param_docs.iter().find(|(n, _)| n == name))
                .map(|(_, desc)| desc.trim())
                .filter(|desc| !desc.is_empty())
                .map(|desc| {
                    Documentation::MarkupContent(MarkupContent {
                        kind: MarkupKind::Markdown,
                        value: desc.to_string(),
                    })
                }),
        })
        .collect();
    let signature = SignatureInformation {
        label,
        documentation: doc_md.map(|value| {
            Documentation::MarkupContent(MarkupContent {
                kind: MarkupKind::Markdown,
                value,
            })
        }),
        parameters: Some(parameters),
        active_parameter: Some(active),
    };
    SignatureHelp {
        signatures: vec![signature],
        active_signature: Some(0),
        active_parameter: Some(active),
    }
}
