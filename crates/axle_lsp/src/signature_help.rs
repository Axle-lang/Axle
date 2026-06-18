//! `textDocument/signatureHelp` handler.
//!
//! Walk the HIR looking for the innermost `Call` expression whose
//! span contains the cursor, then render the callee's signature
//! with the cursor's argument index highlighted.
//!
//! Enclosing-call search is O(n) but files never have more than a
//! few thousand expressions; the SpanIndex-based path can't be used
//! directly because it keys on expressions that *start* at an
//! offset — a call's left parenthesis sits strictly inside the call
//! span, so we need a containment walk.

use crate::conversions::position_to_offset;
use crate::document::Document;
use axle_hir::{
    walk_hir_expr, walk_hir_program, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction,
    HirProgram, HirVisit,
};
use tower_lsp::lsp_types::{
    ParameterInformation, ParameterLabel, Position, SignatureHelp, SignatureInformation,
};

pub fn signature_at(doc: &Document, position: Position) -> Option<SignatureHelp> {
    let report = doc.report.as_ref()?;
    let analysis = report.analysis.as_ref()?;
    let offset = position_to_offset(&doc.rope, position)?;
    let call = find_enclosing_call(&analysis.hir, report.source_id, offset)?;
    let callee = resolve_callee(&call.call, &analysis.hir)?;
    let labels = crate::render::param_labels(&analysis.hir, callee);
    let max_param = labels.len().saturating_sub(1) as u32;
    let active = active_param_index(&doc.rope, call.start, call.end, offset).min(max_param);
    Some(render(callee, &analysis.hir, labels, active))
}

struct CallHit {
    call: HirCallExpr,
    start: u32,
    end: u32,
}

fn find_enclosing_call(
    hir: &HirProgram,
    source: axle_diagnostics::SourceId,
    offset: u32,
) -> Option<CallHit> {
    let mut finder = CallFinder {
        source,
        offset,
        best: None,
    };
    walk_hir_program(&mut finder, hir);
    finder.best
}

struct CallFinder {
    source: axle_diagnostics::SourceId,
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

fn resolve_callee<'a>(call: &HirCallExpr, hir: &'a HirProgram) -> Option<&'a HirFunction> {
    match &call.target {
        HirCallTarget::Function(id) => hir.functions.get(id.0 as usize),
        HirCallTarget::Constructor(type_id) => {
            // Ctor function name ends with `::__ctor` — search by name.
            let (_, def) = hir.types.get(type_id.0 as usize)?;
            let name = match def {
                axle_hir::HirTypeDef::Class { name, .. } => name,
                axle_hir::HirTypeDef::Struct { .. }
                | axle_hir::HirTypeDef::Interface { .. }
                | axle_hir::HirTypeDef::Enum { .. }
                | axle_hir::HirTypeDef::Alias { .. } => return None,
            };
            let ctor_name = format!("{}{}", name, axle_hir::naming::CTOR_SUFFIX);
            hir.functions.iter().find(|f| f.name == ctor_name)
        }
        HirCallTarget::Method { class, method } => {
            let (_, def) = hir.types.get(class.0 as usize)?;
            let methods = match def {
                axle_hir::HirTypeDef::Class { methods, .. } => methods,
                _ => return None,
            };
            // `method` indexes into the class's method list (same
            // shape codegen uses in `resolve_method`) — read the
            // specific callee, not `methods.first()`.
            let fid = methods.get(method.0 as usize).copied()?;
            hir.functions.get(fid.0 as usize)
        }
        // An interface call resolves to a contract signature with no
        // backing `HirFunction` body — no single callee to report here.
        HirCallTarget::InterfaceMethod { .. } => None,
        HirCallTarget::Builtin(_)
        | HirCallTarget::VectorBuiltin { .. }
        | HirCallTarget::Lambda(_)
        | HirCallTarget::Import(_) => None,
    }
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
) -> SignatureHelp {
    let label = crate::render::signature_from_labels(hir, callee, &param_labels);
    let parameters: Vec<ParameterInformation> = param_labels
        .iter()
        .map(|p| ParameterInformation {
            label: ParameterLabel::Simple(p.clone()),
            documentation: None,
        })
        .collect();
    let signature = SignatureInformation {
        label,
        documentation: None,
        parameters: Some(parameters),
        active_parameter: Some(active),
    };
    SignatureHelp {
        signatures: vec![signature],
        active_signature: Some(0),
        active_parameter: Some(active),
    }
}
