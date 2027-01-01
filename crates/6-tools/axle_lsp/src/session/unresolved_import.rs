//! The imports of a file that lead nowhere, and why.
//!
//! The compiler keeps going after a `use` it cannot follow, and refuses each place
//! that says the name it should have brought. A file outside its project then shows
//! an error on every line and the cause on none. This is the cause, said once, where
//! it is.
//!
//! Entry: the text of a file, its path and its project. Exit: one
//! [`UnresolvedImport`] per path that reaches no module. A path into the stdlib or
//! into a declared dependency is left to the compiler.

use std::path::Path;

use axle_diagnostics::{SourceId, Span};

use axle_project::model::{self, ProjectModel};
use axle_project::{readable, ModulePlace};

use super::code_tokens::code_tokens;
use super::stdlib;
use super::use_path::{PathSegment, UsePath};

/// A `use` path that reaches no module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnresolvedImport {
    /// The first word the path goes wrong at.
    pub(crate) at: Span,
    /// The name the statement should have brought into scope.
    pub(crate) bound: String,
    pub(crate) message: String,
    pub(crate) hint: String,
}

impl UnresolvedImport {
    /// The unresolved imports of `text`, the file `path` of `project`.
    pub(crate) fn all(
        text: &str,
        source: SourceId,
        path: &Path,
        project: &ProjectModel,
    ) -> Vec<Self> {
        let importer = Importer { path, project };
        UsePath::all(&code_tokens(text, source))
            .iter()
            .filter_map(|import| importer.fault_of(import))
            .collect()
    }
}

/// The file whose imports are followed.
struct Importer<'a> {
    path: &'a Path,
    project: &'a ProjectModel,
}

impl Importer<'_> {
    fn fault_of(&self, import: &UsePath) -> Option<UnresolvedImport> {
        let root = import.segments.first()?;
        if stdlib::is_rooted(&import.names(1)) || self.is_dependency(&root.name) {
            return None;
        }
        let whole = import.segments.len();
        let module_of_an_item = whole.saturating_sub(1);
        if self.is_module(import, whole) || self.is_module(import, module_of_an_item) {
            return None;
        }

        let lost = (1..=whole).find(|reached| self.place(import, *reached).is_none());
        let (reached, message, hint) = match lost {
            Some(1) => (
                1,
                self.unknown_root(&root.name),
                self.dependency_hint(&root.name),
            ),
            Some(reached) if reached < whole => {
                let module = import.names(reached).join("::");
                (
                    reached,
                    format!("There is no module `{module}`"),
                    "Check the path, or create the file of this module.".to_string(),
                )
            }
            // Every word but the last is a folder, which declares nothing.
            Some(_) | None => {
                let folder = import.names(module_of_an_item).join("::");
                (
                    module_of_an_item,
                    format!("`{folder}` is a folder of modules, and declares nothing itself"),
                    "Name the module inside it that declares the item.".to_string(),
                )
            }
        };
        let word = import.segments.get(reached.checked_sub(1)?)?;
        Some(UnresolvedImport {
            at: word.span,
            bound: self.bound_name(import)?.name.clone(),
            message,
            hint,
        })
    }

    fn bound_name<'p>(&self, import: &'p UsePath) -> Option<&'p PathSegment> {
        import.alias.as_ref().or(import.segments.last())
    }

    fn is_dependency(&self, name: &str) -> bool {
        self.project.deps.iter().any(|dep| dep.name == name)
    }

    fn place(&self, import: &UsePath, reached: usize) -> Option<ModulePlace> {
        let folder = self.path.parent()?;
        self.project.place_of(folder, &import.names(reached))
    }

    fn is_module(&self, import: &UsePath, reached: usize) -> bool {
        matches!(self.place(import, reached), Some(ModulePlace::File(_)))
    }

    fn unknown_root(&self, name: &str) -> String {
        format!("`{name}` is not a package this file can use, nor a module beside it")
    }

    /// Where the dependency is to be declared. A manifest that cannot be read
    /// declares none, whatever it says.
    fn dependency_hint(&self, name: &str) -> String {
        if let Some(fault) = model::manifest_fault(self.path) {
            let manifest = readable(&fault.manifest);
            return format!("`{manifest}` cannot be read: {}", fault.message);
        }
        match model::manifest_above(self.path) {
            Some(manifest) => format!(
                "Add `{name}` to the `[dependencies]` of `{}`, the project this file belongs to.",
                readable(&manifest)
            ),
            None => "No `axle.toml` is above this file, so it belongs to no project and has no \
                     dependency."
                .to_string(),
        }
    }
}
