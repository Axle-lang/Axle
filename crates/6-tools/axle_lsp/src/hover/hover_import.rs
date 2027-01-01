//! Hover over the words of a `use` statement.
//!
//! `use` declarations are dropped while lowering, so no HIR node answers under
//! the cursor: the statement is read from the text. A module segment says which
//! module the path reaches there and what it offers; the imported name shows its
//! own declaration and doc, found in the project or in the embedded stdlib
//! metadata.
//!
//! Entry: the document and a byte offset. Exit: a card, or `None` when the offset
//! is on no word of a `use` path or the path resolves to nothing.

use std::fs;
use std::path::Path;

use axle_diagnostics::SourceId;

use axle_hir_exports::StdlibModule;

use axle_project::model::{self, ProjectModel};
use axle_project::ModulePlace;

use crate::session::code_tokens::code_tokens;
use crate::session::declared_item::DeclaredItem;
use crate::session::document::Document;
use crate::session::import_word::{ImportTarget, ImportWord, ImportedItem};
use crate::session::imports::{self, module_use_path};
use crate::session::stdlib::{self, stdlib};

use super::card::Card;
use super::doc_comments::{render_doc_text, DocComments};

/// How many names of a module the hover lists.
const MODULE_EXPORTS_SHOWN: usize = 12;

/// The card of the word of a `use` path at `offset`.
pub(super) fn resolve(doc: &Document, offset: u32) -> Option<Card> {
    let word = ImportWord::at(doc, offset)?;
    let segments = word.segments();
    if stdlib::is_rooted(&segments) {
        let body = describe_stdlib(&segments, word.is_imported_name())?;
        let card = Card::of_code(&segments.join(imports::PATH_SEP));
        return Some(card.with_section(Some(body)));
    }

    let file = doc.path.as_deref()?;
    let target = word.target(file, doc)?;
    let model = model::discover(file);
    Some(match target {
        ImportTarget::Item(item) => item.card(&model),
        ImportTarget::Module(place) => module_card(&segments, &place, &model),
    })
}

impl ImportedItem {
    /// The declaration as its author wrote it, where it is, and its own doc.
    fn card(&self, model: &ProjectModel) -> Card {
        let text = self.source.file(self.declared.name_span.source());
        let doc = text.and_then(|file| {
            DocComments::scan(&file.text).markdown_for(&file.text, self.declared.start)
        });
        Card::of_code(&self.declared.head)
            .with_role(&format!("from `{}`", model.shown(&self.file)))
            .with_section(doc)
    }
}

/// The module `segments` reaches: where it is, and what another file may import.
fn module_card(segments: &[&str], place: &ModulePlace, model: &ProjectModel) -> Card {
    let (what, path) = match place {
        ModulePlace::File(path) => ("module", path),
        ModulePlace::Folder(path) => ("folder of modules", path),
    };
    let names = match place {
        ModulePlace::File(path) => names_offered_by(path),
        ModulePlace::Folder(_) => Vec::new(),
    };
    Card::of_code(&segments.join(imports::PATH_SEP))
        .with_role(&format!("{what} — `{}`", model.shown(path)))
        .with_section(sample_of(&names))
}

/// The items of `file` that another file may import, in the order written.
fn names_offered_by(file: &Path) -> Vec<String> {
    let text = fs::read_to_string(file).unwrap_or_default();
    let tokens = code_tokens(&text, SourceId::ANONYMOUS);
    DeclaredItem::all(&text, &tokens)
        .into_iter()
        .filter(DeclaredItem::is_importable)
        .map(|item| item.name)
        .collect()
}

/// The first names of a list, and how many more there are; `None` for an empty one.
fn sample_of(names: &[String]) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    let shown: Vec<String> = names
        .iter()
        .take(MODULE_EXPORTS_SHOWN)
        .map(|name| format!("`{name}`"))
        .collect();
    let more = match names.len().saturating_sub(MODULE_EXPORTS_SHOWN) {
        0 => String::new(),
        count => format!(" and {count} more"),
    };
    Some(format!("{}{more}", shown.join(", ")))
}

/// What `segments` names in the stdlib. The last word of an import can name a whole
/// module (`use std::io::console`) as well as a symbol.
fn describe_stdlib(segments: &[&str], is_imported_name: bool) -> Option<String> {
    if let Some(module) = describe_stdlib_module(&segments.join("/")) {
        return Some(module);
    }
    if !is_imported_name {
        return None;
    }
    let (name, module) = segments.split_last()?;
    let module_path = module.join("/");
    let inside = format!("{module_path}/");
    let mut modules = stdlib().modules.iter();
    modules.find_map(|module| {
        let is_searched = module.path == module_path || module.path.starts_with(&inside);
        is_searched.then(|| describe_symbol(module, name)).flatten()
    })
}

fn describe_symbol(module: &StdlibModule, name: &str) -> Option<String> {
    let from = format!("`{}`", module_use_path(&module.path));
    let hir = &module.hir;
    if let Some(class) = hir.classes.iter().find(|c| c.name == name) {
        return Some(symbol_block("class", name, &from, class.doc.as_deref()));
    }
    if let Some(declared) = hir.types.iter().find(|t| t.name == name) {
        return Some(symbol_block("type", name, &from, declared.doc.as_deref()));
    }
    if let Some(constant) = hir.consts.iter().find(|c| c.name == name) {
        return Some(symbol_block(
            "constant",
            name,
            &from,
            constant.doc.as_deref(),
        ));
    }
    if hir.traits.iter().any(|t| t.name == name) {
        return Some(symbol_block("trait", name, &from, None));
    }
    let function = hir.functions.iter().find(|f| f.name == name)?;
    Some(symbol_block(
        "function",
        name,
        &from,
        function.doc.as_deref(),
    ))
}

/// The stdlib module at `module_path` and a sample of what it exports.
fn describe_stdlib_module(module_path: &str) -> Option<String> {
    let module = stdlib().modules.iter().find(|m| m.path == module_path);
    let inside = format!("{module_path}/");
    let mut names: Vec<String> = match module {
        Some(module) => {
            let classes = module.hir.classes.iter().map(|class| class.name.clone());
            let types = module.hir.types.iter().map(|ty| ty.name.clone());
            classes.chain(types).collect()
        }
        None => stdlib()
            .modules
            .iter()
            .filter_map(|module| module.path.strip_prefix(&inside)?.split('/').next())
            .map(str::to_string)
            .collect(),
    };
    names.sort_unstable();
    names.dedup();
    if module.is_none() && names.is_empty() {
        return None;
    }
    let heading = format!("stdlib module `{}`", module_use_path(module_path));
    Some(match sample_of(&names) {
        Some(sample) => format!("{heading}\n\n{sample}"),
        None => heading,
    })
}

fn symbol_block(kind: &str, name: &str, from: &str, doc: Option<&str>) -> String {
    let mut out = format!("{kind} `{name}` — from {from}");
    if let Some(doc) = doc.map(render_doc_text).filter(|d| !d.is_empty()) {
        out.push_str(&format!("\n\n---\n\n{doc}"));
    }
    out
}
