//! What a word of a `use` statement names.
//!
//! Each word is a place of its own: a module segment names the module the path
//! reaches there, the last word the item, or the module, it imports. An item is
//! followed through the `pub use` of the files that hand it on, up to the file that
//! declares it.
//!
//! Entry: a document and a byte offset. Exit: the module or the item under it;
//! `None` outside a `use` path, and for a path that leads nowhere.

use std::fs;
use std::path::{Path, PathBuf};

use axle_diagnostics::SourceMap;
use axle_project::graph::canon;
use axle_project::model::{self, ProjectModel};
use axle_project::ModulePlace;

use super::code_tokens::code_tokens;
use super::declared_item::DeclaredItem;
use super::document::Document;
use super::use_path::UsePath;

/// How many files an item may be handed on through. Two files that re-export each
/// other would otherwise be followed without end.
const MAX_RE_EXPORTS: usize = 16;

/// A word of a `use` path, with the path that leads to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImportWord {
    path: UsePath,
    /// How many segments lead to the word, itself included.
    reached: usize,
}

/// What an [`ImportWord`] names in the project.
#[derive(Debug)]
pub(crate) enum ImportTarget {
    Module(ModulePlace),
    Item(ImportedItem),
}

/// The declaration of an imported name.
#[derive(Debug)]
pub(crate) struct ImportedItem {
    pub(crate) file: PathBuf,
    /// The one file the spans of `declared` address.
    pub(crate) source: SourceMap,
    pub(crate) declared: DeclaredItem,
}

impl ImportWord {
    /// The word of a `use` path that `offset` touches. An alias names what the path
    /// before it does.
    pub(crate) fn at(doc: &Document, offset: u32) -> Option<Self> {
        let paths = UsePath::all(&doc.code_tokens());
        paths.into_iter().find_map(|path| {
            let whole = path.segments.len();
            let alias = path.alias.iter().map(|alias| (alias, whole));
            let segments = path.segments.iter().zip(1..);
            let (_, reached) = segments
                .chain(alias)
                .find(|(word, _)| word.span.start() <= offset && offset <= word.span.end())?;
            Some(Self { path, reached })
        })
    }

    /// The path up to the word.
    pub(crate) fn segments(&self) -> Vec<&str> {
        self.path.names(self.reached)
    }

    /// Whether the word is the name the statement imports.
    pub(crate) fn is_imported_name(&self) -> bool {
        self.reached == self.path.segments.len()
    }

    /// What the word names, for the file `from` that holds the statement.
    pub(crate) fn target(&self, from: &Path, doc: &Document) -> Option<ImportTarget> {
        let search = Search {
            doc,
            file: from.to_path_buf(),
            model: model::discover(from),
        };
        let segments = self.segments();
        match search.place_of(&segments) {
            Some(place) => Some(ImportTarget::Module(place)),
            None if self.is_imported_name() => search
                .item(&segments, MAX_RE_EXPORTS)
                .map(ImportTarget::Item),
            None => None,
        }
    }

    /// The first file the path goes through after a word that names a folder.
    pub(crate) fn next_file(&self, from: &Path, doc: &Document) -> Option<PathBuf> {
        let search = Search {
            doc,
            file: from.to_path_buf(),
            model: model::discover(from),
        };
        (self.reached + 1..=self.path.segments.len()).find_map(|reached| {
            match search.place_of(&self.path.names(reached))? {
                ModulePlace::File(file) => Some(file),
                ModulePlace::Folder(_) => None,
            }
        })
    }
}

/// Resolving the paths written in one file of a project.
struct Search<'a> {
    doc: &'a Document,
    file: PathBuf,
    model: ProjectModel,
}

impl Search<'_> {
    fn place_of(&self, segments: &[&str]) -> Option<ModulePlace> {
        let folder = self.file.parent().unwrap_or_else(|| Path::new("."));
        self.model.place_of(folder, segments)
    }

    /// The declaration of the item `segments` ends on, in the module before it or in
    /// the one that module takes it from.
    fn item(&self, segments: &[&str], re_exports: usize) -> Option<ImportedItem> {
        let (name, module) = segments.split_last()?;
        let ModulePlace::File(file) = self.place_of(module)? else {
            return None;
        };
        let text = self.text_of(&file)?;
        let mut source = SourceMap::new();
        let id = source.add_file(file.clone(), text.clone());
        let tokens = code_tokens(&text, id);

        let mut items = DeclaredItem::all(&text, &tokens).into_iter();
        if let Some(declared) = items.find(|item| item.name == *name) {
            return Some(ImportedItem {
                file,
                source,
                declared,
            });
        }

        let mut handed_on = UsePath::all(&tokens).into_iter();
        let path = handed_on.find(|path| path.binds(name))?;
        let there = Search {
            doc: self.doc,
            model: model::discover(&file),
            file,
        };
        there.item(&path.names(path.segments.len()), re_exports.checked_sub(1)?)
    }

    /// The text the last analysis read, which an open buffer wins over the disk in.
    fn text_of(&self, file: &Path) -> Option<String> {
        let path = canon(file);
        let analysed = self.doc.report.as_ref().and_then(|report| {
            let mut files = report.source_map.files().iter();
            files.find(|known| known.path == path)
        });
        match analysed {
            Some(known) => Some(known.text.to_string()),
            None => fs::read_to_string(file).ok(),
        }
    }
}
