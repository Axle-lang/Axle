//! Quick fixes for an undefined name (`E0002`).
//!
//! Two complementary fixes are offered:
//!
//! - *Add import* — when the name is a stdlib class / trait / function /
//!   type, insert `use std::…::X;` after the last existing `use`. The path is
//!   the full module path the compiler's own diagnostic hint suggests, so the
//!   inserted import always resolves.
//! - *Replace* — the closest name **in scope at the diagnostic** that reads as
//!   a typo of the undefined one ([`edit_distance::typo_distance`], the
//!   compiler's own rule); never the name itself (distance `0`). In scope
//!   means the enclosing function's parameters and the locals declared before
//!   the diagnostic in a block still open there, the free functions and the
//!   globals — a local of an unrelated function or of a closed block is not a
//!   replacement that resolves.
//!
//! The offending name comes from sema's structured payload on the diagnostic;
//! the message text is read only for a client that dropped `data`.

use tower_lsp::lsp_types::{CodeAction, Diagnostic, Position, Range, TextEdit, Url};

use axle_common::edit_distance;
use axle_diagnostics::SourceId;
use axle_hir_core::naming;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::program::HirProgram;

use axle_sema::SemanticErrorData;

use super::edit::{CodeActionBuilder, Preference};
use super::local_scope::LocalScope;
use crate::session::conversions;
use crate::session::document::{AnalysisOrigin, Document};
use crate::session::imports::{self, module_use_path};
use crate::session::stdlib::stdlib;

/// Most replacement suggestions offered for one typo.
const MAX_SUGGESTIONS: usize = 3;

/// The import and replacement fixes for one `E0002` diagnostic.
pub(crate) fn actions(doc: &Document, diag: &Diagnostic, uri: &Url) -> Vec<CodeAction> {
    let Some(undefined) = undefined_name(diag) else {
        return Vec::new();
    };
    // Imports first (they're the likely fix for a known stdlib name), then
    // typo replacements. Auto-import reads only the stdlib metadata, so a
    // missing HIR must not suppress it.
    let mut out = import_actions(&undefined, uri, imports::insert_position(&doc.rope));
    // Replacements match a name, so they read the name policy — current, else
    // last-good — and keep working mid-error.
    let analyses = doc.name_analyses();
    if let Some(&(analysis, origin)) = analyses.first() {
        let scope = ScopeSite::of(doc, diag, origin);
        let names = visible_names(&analysis.hir, scope);
        out.extend(suggest_replacements(&undefined, diag.range, uri, &names));
    }
    out
}

/// Where the diagnostic sits, when the analysis' byte offsets still address
/// the live rope — only the current analysis qualifies.
#[derive(Debug, Clone, Copy)]
struct ScopeSite {
    source: SourceId,
    offset: u32,
}

impl ScopeSite {
    /// The site of `diag` in `doc`, or `None` for a last-good analysis whose
    /// offsets no longer address the rope.
    fn of(doc: &Document, diag: &Diagnostic, origin: AnalysisOrigin) -> Option<Self> {
        match origin {
            AnalysisOrigin::Current => Some(Self {
                source: doc.report.as_ref()?.source_id,
                offset: conversions::position_to_offset(&doc.rope, diag.range.start)?,
            }),
            AnalysisOrigin::LastGood => None,
        }
    }
}

/// The names a replacement may offer at `scope`: free functions and globals
/// always, plus the parameters and earlier locals of the enclosing function
/// when the site is known.
fn visible_names(hir: &HirProgram, scope: Option<ScopeSite>) -> Vec<&str> {
    let functions = hir
        .functions
        .iter()
        .filter(|f| matches!(f.kind, HirFunctionKind::Free))
        .filter(|f| !naming::is_synthetic_function(&f.name) && !naming::is_internal(&f.name))
        .map(|f| f.name.as_str());
    let globals = hir.globals.iter().map(|g| g.name.as_str());
    let mut names: Vec<&str> = functions.chain(globals).collect();

    let enclosing = scope.and_then(|site| {
        hir.user_function_at(site.source, site.offset)
            .map(|f| (f, site))
    });
    if let Some((function, site)) = enclosing {
        names.extend(
            function
                .params
                .iter()
                .map(|p| p.name.as_str())
                .filter(|name| *name != naming::SELF_PARAM_NAME),
        );
        let in_scope = LocalScope::at(function, site.source, site.offset);
        names.extend(
            function
                .locals
                .iter()
                .filter(|l| in_scope.admits(l))
                .map(|l| l.name.as_str()),
        );
    }
    names.retain(|name| !naming::is_internal(name));
    names
}

/// The offending name of an `E0002` diagnostic: the structured payload when
/// the client round-tripped `data`, else the name read out of the message.
fn undefined_name(diag: &Diagnostic) -> Option<String> {
    let structured = diag
        .data
        .as_ref()
        .and_then(|v| serde_json::from_value::<SemanticErrorData>(v.clone()).ok());
    match structured {
        Some(SemanticErrorData::UndefinedName { name, .. })
        | Some(SemanticErrorData::StdlibTypeNeedsUse { name, .. }) => Some(name),
        Some(SemanticErrorData::None) | None => name_from_message(&diag.message),
    }
}

/// Extract the offending name from any of the E0002 phrasings:
/// "Undefined variable: X", "Undefined function: X", "`X` is not in scope".
fn name_from_message(message: &str) -> Option<String> {
    for tag in ["Undefined variable:", "Undefined function:"] {
        if let Some((_, rest)) = message.split_once(tag) {
            let name = rest.trim().trim_matches(['\'', '`']).trim();
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }
    if message.contains("is not in scope") {
        // "`X` is not in scope" — the backticked first token.
        let start = message.find('`')? + 1;
        let end = message[start..].find('`')? + start;
        let name = message[start..end].trim();
        if !name.is_empty() {
            return Some(name.to_string());
        }
    }
    None
}

/// Offer `use std::…::Name;` quick fixes for every stdlib export that
/// matches `name`. The path is the full metadata module path with `/`
/// rewritten to `::` — identical to the compiler's own diagnostic
/// hint, so the inserted import always resolves.
fn import_actions(name: &str, uri: &Url, import_at: Position) -> Vec<CodeAction> {
    let meta = stdlib();
    let mut targets: Vec<(&'static str, String)> = Vec::new();
    if let Some((path, _)) = meta.find_class_any_module(name) {
        targets.push(("class", path.to_string()));
    }
    if let Some((path, _)) = meta.find_trait_any_module(name) {
        targets.push(("trait", path.to_string()));
    }
    for module in &meta.modules {
        if module.hir.functions.iter().any(|f| f.name == name) {
            targets.push(("function", module.path.clone()));
        }
        if module.hir.types.iter().any(|t| t.name == name) {
            targets.push(("type", module.path.clone()));
        }
    }
    targets.sort();
    targets.dedup();

    targets
        .into_iter()
        .enumerate()
        .map(|(rank, (kind, path))| {
            let preference = match rank {
                0 => Preference::Preferred,
                _ => Preference::Alternative,
            };
            import_action(uri, import_at, name, kind, &path, preference)
        })
        .collect()
}

fn import_action(
    uri: &Url,
    at: Position,
    name: &str,
    kind: &str,
    module_path: &str,
    preference: Preference,
) -> CodeAction {
    let insertion = TextEdit {
        range: Range { start: at, end: at },
        new_text: imports::use_line(module_path, name),
    };
    let use_path = module_use_path(module_path);
    CodeActionBuilder::quick_fix(format!("Import `{name}` ({kind}) from `{use_path}`"))
        .editing(uri, vec![insertion])
        .ranked(preference)
        .build()
}

fn suggest_replacements(
    undefined: &str,
    range: Range,
    uri: &Url,
    names: &[&str],
) -> Vec<CodeAction> {
    let mut candidates: Vec<(usize, &str)> = names
        .iter()
        .filter_map(|name| Some((edit_distance::typo_distance(undefined, name)?, *name)))
        .collect();
    // Distance 0 is the name itself: offering it back replaces nothing.
    candidates.retain(|(d, _)| *d > 0);
    // Tie-break on the name so duplicates are adjacent: `dedup_by` sees only
    // neighbours.
    candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
    candidates.dedup_by(|a, b| a.1 == b.1);
    candidates.truncate(MAX_SUGGESTIONS);

    candidates
        .into_iter()
        .map(|(_, name)| replace_action(uri, range, undefined, name))
        .collect()
}

fn replace_action(uri: &Url, range: Range, undefined: &str, replacement: &str) -> CodeAction {
    let rewrite = TextEdit {
        range,
        new_text: replacement.to_string(),
    };
    CodeActionBuilder::quick_fix(format!("Replace `{undefined}` with `{replacement}`"))
        .editing(uri, vec![rewrite])
        .ranked(Preference::Alternative)
        .build()
}
