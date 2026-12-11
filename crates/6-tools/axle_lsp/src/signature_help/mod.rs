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

pub(crate) mod call_site;
mod export;
pub(crate) use export::builtin_signature;
mod lexical;
mod trait_method;

use tower_lsp::lsp_types::{
    Documentation, MarkupContent, MarkupKind, ParameterInformation, ParameterLabel, Position,
    SignatureHelp, SignatureInformation,
};

use axle_diagnostics::SourceId;
use axle_hir_core::naming;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
use axle_hir::visitor::{walk_hir_expr, walk_hir_program, HirVisit};

use crate::completion::{ExtentTrust, ReceiverSite};
use crate::hover::render::param_labels;
use crate::session::conversions::position_to_offset;
use crate::session::document::{AnalysisOrigin, Document};
use call_site::UserArgIndex;
use lexical::LexCallee;

/// One signature-help request: the document and the cursor offset in its
/// live rope, threaded through both resolution paths.
struct SignatureRequest<'a> {
    doc: &'a Document,
    offset: u32,
}

pub fn signature_at(doc: &Document, position: Position) -> Option<SignatureHelp> {
    let offset = position_to_offset(&doc.rope, position)?;
    let request = SignatureRequest { doc, offset };
    request
        .hir_signature()
        .or_else(|| request.lexical_signature())
}

impl SignatureRequest<'_> {
    /// Primary path: the innermost HIR `Call` whose span contains the cursor.
    /// Requires offsets that match the current rope, so it only fires when
    /// lex + parse are clean (`report.analysis` present and accurate).
    fn hir_signature(&self) -> Option<SignatureHelp> {
        let (report, analysis) = self.doc.current_analysis()?;
        let call = find_enclosing_call(&analysis.hir, report.source_id, self.offset)?;
        let active = UserArgIndex::at_cursor(
            &self.doc.rope,
            &call.call,
            call.end,
            report.source_id,
            self.offset,
        )
        .as_lsp();
        if let Some(callee) = resolve_callee(&call.call, &analysis.hir) {
            // The callee's doc comment, when it lives in this document — shown as
            // the signature's documentation block, with each `@param` body bound
            // to its parameter slot.
            let (doc_md, param_docs) = self.callee_docs(report.source_id, callee);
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
            if let Some(h) = trait_method::trait_method_signature_help(
                &analysis.hir,
                trait_id,
                method_index,
                active,
            ) {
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
            if let Some(cls) = constructor_class_name(*type_id, &analysis.hir)
                .and_then(export::resolve_stdlib_class)
            {
                return Some(export::render_ctor(cls, active));
            }
        }
        None
    }
}

/// The type name a `Constructor(type_id)` target builds, when `type_id` is a
/// class or exception, so a stdlib constructor signature can be recovered from
/// the metadata.
fn constructor_class_name(type_id: axle_hir_core::ids::TypeId, hir: &HirProgram) -> Option<&str> {
    match hir.types.get(type_id.0 as usize)? {
        (_, HirTypeDef::Class { name, .. }) | (_, HirTypeDef::Exception { name, .. }) => Some(name),
        _ => None,
    }
}

impl SignatureRequest<'_> {
    /// Fallback path for an incomplete call the parser couldn't form: scan
    /// the rope for the enclosing open `(`, read the callee before it, and
    /// resolve it by name. Resolution is tried against the current HIR first,
    /// then the last-good one — a `receiver.method(` receiver is often a local
    /// in a function body the broken edit dropped from the current analysis,
    /// so its declared type survives only in the last-good snapshot. The open
    /// paren and active-parameter come purely from the rope, so they stay
    /// accurate even when HIR offsets are stale.
    fn lexical_signature(&self) -> Option<SignatureHelp> {
        let doc = self.doc;
        let offset = self.offset;
        let paren = lexical::innermost_open_paren(&doc.rope, offset)?;
        let target = lexical::read_callee_before(&doc.rope, paren)?;
        let active = u32::try_from(call_site::separators_before(
            &doc.rope, paren, offset, offset,
        ))
        .unwrap_or(u32::MAX);
        for (hir, origin) in self.name_hir_candidates() {
            let site = ReceiverSite {
                source: doc.report.as_ref().map(|report| report.source_id),
                offset,
                extents: ExtentTrust::of(doc, origin),
            };
            let Some((callee, is_method)) = target.resolve(hir, site) else {
                continue;
            };
            // A free callee resolves by name only and its byte offsets are stale
            // mid-edit, so it carries no per-parameter doc. A method callee from the
            // *current* analysis has valid offsets and its `@param` docs are
            // recovered; one from a stale last-good snapshot leaves them off.
            let (doc_md, param_docs) = if is_method && origin == AnalysisOrigin::Current {
                doc.current_analysis()
                    .map(|(report, _)| self.callee_docs(report.source_id, callee))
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

    /// The HIRs to resolve symbol *names* from, in priority order, each paired
    /// with its origin — the name policy projected from
    /// [`Document::name_analyses`] onto the HIR. The current analysis comes
    /// first; the last-good snapshot follows so a name dropped from a broken
    /// edit still resolves.
    fn name_hir_candidates(&self) -> Vec<(&HirProgram, AnalysisOrigin)> {
        self.doc
            .name_analyses()
            .into_iter()
            .map(|(analysis, origin)| (&analysis.hir, origin))
            .collect()
    }

    /// The callee's documentation and `@param` bodies, recovered from this
    /// document's source when the callee is declared in it (`source_id`).
    /// Empty for a callee declared elsewhere — its byte offsets don't address
    /// this rope, so no doc block can be bound from here.
    fn callee_docs(
        &self,
        source_id: SourceId,
        callee: &HirFunction,
    ) -> (Option<String>, Vec<(String, String)>) {
        if callee.span.source() != source_id {
            return (None, Vec::new());
        }
        let (src, comments) = self.doc.doc_comments();
        (
            comments.markdown_for(src, callee.span.start()),
            comments.params_for(src, callee.span.start()),
        )
    }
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
    let labels = param_labels(hir, callee);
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
        if expr.span.contains(self.source, self.offset) {
            if let HirExprKind::Call(call) = &expr.kind {
                let length = expr.span.len();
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
                HirTypeDef::Class { name, .. } | HirTypeDef::Exception { name, .. } => name,
                HirTypeDef::Struct { .. }
                | HirTypeDef::Trait { .. }
                | HirTypeDef::Enum { .. }
                | HirTypeDef::Alias { .. } => return None,
            };
            let ctor_name = format!("{}{}", name, naming::CTOR_SUFFIX);
            hir.functions.iter().find(|f| f.name == ctor_name)
        }
        HirCallTarget::Method { class, method } => {
            let (_, def) = hir.types.get(class.0 as usize)?;
            let methods = match def {
                HirTypeDef::Class { methods, .. } | HirTypeDef::Exception { methods, .. } => {
                    methods
                }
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

/// The innermost call enclosing `offset` with the user-argument slot the
/// cursor sits in. That slot may address a not-yet-typed trailing argument,
/// so callers that index parameters clamp or bound-check it. Shared with
/// hover.
pub(crate) fn enclosing_argument(
    hir: &HirProgram,
    rope: &ropey::Rope,
    source: SourceId,
    offset: u32,
) -> Option<(HirCallExpr, UserArgIndex)> {
    let hit = find_enclosing_call(hir, source, offset)?;
    let index = UserArgIndex::at_cursor(rope, &hit.call, hit.end, source, offset);
    Some((hit.call, index))
}

fn render(
    callee: &HirFunction,
    hir: &HirProgram,
    param_labels: Vec<String>,
    active: u32,
    doc_md: Option<String>,
    param_docs: Vec<(String, String)>,
) -> SignatureHelp {
    let label = crate::hover::render::signature_from_labels(hir, callee, &param_labels);
    // Raw parameter names line up index-for-index with `param_labels`
    // (both skip the synthetic `self`), so a label's `@param` body is the
    // one keyed by the parameter's raw spelling.
    let raw_names = crate::hover::render::param_names(hir, callee);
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
