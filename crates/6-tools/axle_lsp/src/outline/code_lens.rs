//! `textDocument/codeLens` + `codeLens/resolve`.
//!
//! "N references" above every function of the file, "N declarers" above every
//! class and trait. The first request places the lenses; the client asks for the
//! count of each one as it scrolls into view, and a click lists the locations.
//!
//! The author of a generic wrote one declaration, and the program holds one
//! record of it per instance. The declaration carries one lens, which counts the
//! uses of every instance.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use tower_lsp::lsp_types::{CodeLens, Command, Location, Url};

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};

use axle_hir::program::{HirFunction, HirTypeDef};

use crate::navigation::references::RefTarget;
use crate::navigation::type_nav;
use crate::navigation::unit_view::UnitView;
use crate::session::analysis::Analysis;
use crate::session::conversions::to_tower_range;
use crate::session::document::Document;

/// The editor command a click runs: it opens the list of locations it is given.
const SHOW_LOCATIONS: &str = "editor.action.showReferences";

/// What a lens counts.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "lowercase")]
enum Counted {
    /// The uses of a function or a method.
    Refs { id: FunctionId },
    /// The types that name a class or a trait as their base or their contract.
    Impls { id: TypeId },
}

/// What a lens carries from the first request to the one that resolves it, which
/// names no document of its own.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct LensData {
    #[serde(flatten)]
    counted: Counted,
    uri: Url,
}

impl LensData {
    fn of(lens: &CodeLens) -> Option<Self> {
        serde_json::from_value(lens.data.clone()?).ok()
    }
}

/// The document `lens` was placed in.
pub fn lens_uri(lens: &CodeLens) -> Option<Url> {
    LensData::of(lens).map(|data| data.uri)
}

/// The lenses of the file, not counted yet.
pub fn code_lens(doc: &Document, uri: &Url) -> Vec<CodeLens> {
    let Some((report, _)) = doc.current_analysis() else {
        return Vec::new();
    };
    let Some(unit) = UnitView::of_report(report) else {
        return Vec::new();
    };

    let mut declarations = HashSet::new();
    let functions = unit
        .hir
        .functions_written_in(report.source_id)
        .filter_map(|f| {
            let name = RefTarget::Function(f.id).declaration_name_span(&unit)?;
            declarations
                .insert(name)
                .then_some((name, Counted::Refs { id: f.id }))
        });
    let types = unit
        .hir
        .types_written_in(report.source_id)
        .filter(|(_, def)| may_be_declared_by_others(def))
        .filter_map(|(id, _)| Some((unit.hir.type_def_span(id)?, Counted::Impls { id })));

    functions
        .chain(types)
        .filter_map(|(place, counted)| unit.lens(place, counted, uri))
        .collect()
}

/// Count what `lens` announces. A lens that cannot be resolved gets an empty
/// title: left without a command, the client would ask again without end.
pub fn resolve(doc: &Document, uri: &Url, mut lens: CodeLens) -> CodeLens {
    let command = counted_command(doc, uri, &lens).unwrap_or_default();
    lens.command = Some(command);
    lens
}

fn counted_command(doc: &Document, uri: &Url, lens: &CodeLens) -> Option<Command> {
    let (report, analysis) = doc.current_analysis()?;
    let unit = UnitView::of_report(report)?;
    let (noun, spans) = match LensData::of(lens)?.counted {
        Counted::Refs { id } => ("reference", analysis.uses_of_declaration(id)?),
        Counted::Impls { id } => ("declarer", unit.declarer_spans(id)),
    };
    let locations: Vec<Location> = spans
        .into_iter()
        .filter_map(|span| unit.location_of(span, uri))
        .collect();
    Some(Command {
        title: count_title(locations.len(), noun),
        command: SHOW_LOCATIONS.to_string(),
        arguments: Some(vec![
            serde_json::to_value(uri).ok()?,
            serde_json::to_value(lens.range.start).ok()?,
            serde_json::to_value(locations).ok()?,
        ]),
    })
}

/// `"3 references"` / `"1 reference"` / `"no references"`.
fn count_title(count: usize, noun: &str) -> String {
    match count {
        0 => format!("no {noun}s"),
        1 => format!("1 {noun}"),
        _ => format!("{count} {noun}s"),
    }
}

/// Whether another type can name `def` in its header.
fn may_be_declared_by_others(def: &HirTypeDef) -> bool {
    match def {
        HirTypeDef::Class { .. } | HirTypeDef::Exception { .. } | HirTypeDef::Trait { .. } => true,
        HirTypeDef::Struct { .. } | HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => false,
    }
}

impl Analysis {
    /// Every use of the declaration `function` is a record of, whichever instance
    /// of it the use names. A use written inside a generic body is one place in
    /// the text, however many instances hold it.
    fn uses_of_declaration(&self, function: FunctionId) -> Option<Vec<Span>> {
        let declared = self.hir.try_function(function)?;
        let mut places = HashSet::new();
        let uses = self
            .hir
            .functions
            .iter()
            .filter(|f| is_same_declaration(f, declared))
            .flat_map(|f| self.call_sites().naming(f.id))
            .copied()
            .filter(|site| places.insert(*site))
            .collect();
        Some(uses)
    }
}

/// Whether two records come from one `fn` of the text. A method carries the span
/// of its class, so its body tells it from its siblings, and its name tells two
/// that have none.
fn is_same_declaration(a: &HirFunction, b: &HirFunction) -> bool {
    a.span == b.span && a.body.span == b.body.span && a.member_name() == b.member_name()
}

impl UnitView<'_> {
    fn lens(&self, place: Span, counted: Counted, uri: &Url) -> Option<CodeLens> {
        let data = LensData {
            counted,
            uri: uri.clone(),
        };
        Some(CodeLens {
            range: to_tower_range(self.source_map.span_to_lsp_range(place)?),
            command: None,
            data: Some(serde_json::to_value(data).ok()?),
        })
    }

    fn declarer_spans(&self, target: TypeId) -> Vec<Span> {
        type_nav::declarers(self.hir, target)
            .into_iter()
            .filter_map(|declarer| self.hir.type_def_span(declarer))
            .collect()
    }
}
