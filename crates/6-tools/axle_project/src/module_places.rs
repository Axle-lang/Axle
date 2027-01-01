//! What a module path written in a file is on disk, and how that place is shown.
//!
//! The import [`graph`](crate::graph) asks which files join a unit; an editor asks
//! about one path, often half written, under the mouse. Both resolve through
//! [`module_dir_for`] and the crate's ports, so a path cannot lead an editor to
//! another file than the one compiled.
//!
//! Entry: a discovered project and a path. Exit: a place, or `None` for a path into
//! the stdlib or one that names nothing.

use std::path::{Path, PathBuf};

use crate::layout;
use crate::model::{Dep, ProjectModel};
use crate::pathutil::{canon, readable};
use crate::ports::{resolve, ActivePorts};
use crate::use_paths::module_dir_for;

/// Where a module path leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModulePlace {
    /// The file of a module, or the root file of a package.
    File(PathBuf),
    /// A folder of modules that no file stands for.
    Folder(PathBuf),
}

impl ModulePlace {
    /// The place whose path is `base`, without an extension.
    fn at(base: &Path, ports: &ActivePorts) -> Option<Self> {
        let file = resolve::module_file(base, ports).ok().flatten();
        match file {
            Some(file) => Some(Self::File(file)),
            None => canon(base)
                .is_dir()
                .then(|| Self::Folder(base.to_path_buf())),
        }
    }
}

impl ProjectModel {
    /// What `segments`, written in a file of the folder `dir`, names.
    ///
    /// A module beside the file wins over a dependency of the same name, which is
    /// the order the compiler looks in.
    pub fn place_of(&self, dir: &Path, segments: &[&str]) -> Option<ModulePlace> {
        if segments == [layout::SEG_CRATE] {
            return Some(ModulePlace::File(self.entry.clone()));
        }
        let base = module_dir_for(dir, &self.root, segments)?;
        ModulePlace::at(&base, &self.ports).or_else(|| self.place_in_a_dependency(segments))
    }

    fn place_in_a_dependency(&self, segments: &[&str]) -> Option<ModulePlace> {
        let (name, inside) = segments.split_first()?;
        let dependency = self.deps.iter().find(|dep| dep.name == *name)?;
        match inside {
            [] => Some(dependency.root_place()),
            _ => {
                let base = module_dir_for(&dependency.root, &dependency.root, inside)?;
                ModulePlace::at(&base, &dependency.ports)
            }
        }
    }

    /// `path` from the folder of this project, or whole for a file outside it.
    pub fn shown(&self, path: &Path) -> String {
        let is_sources = self.root.file_name().is_some_and(|n| n == layout::SRC_DIR);
        let folder: &Path = match self.root.parent() {
            Some(package) if is_sources => package,
            Some(_) | None => &self.root,
        };
        let path = canon(path);
        readable(path.strip_prefix(canon(folder)).unwrap_or(&path))
    }
}

impl Dep {
    fn root_place(&self) -> ModulePlace {
        let file = self.root.join(layout::LIB_ENTRY_FILE);
        match file.is_file() {
            true => ModulePlace::File(file),
            false => ModulePlace::Folder(self.root.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{env, fs, process};

    use super::*;
    use crate::model::discover;

    /// A program `app` that depends on the library `shapes`, in a folder of its own.
    struct Workspace {
        folder: PathBuf,
    }

    impl Workspace {
        fn create(tag: &str) -> Self {
            let folder = env::temp_dir().join(format!("axle_places_{}_{tag}", process::id()));
            let files = [
                (
                    "app/axle.toml",
                    "[package]\nname = \"app\"\n\n[dependencies]\nshapes = { path = \"../shapes\" }\n",
                ),
                ("app/src/main.axle", "fn main() : void {}\n"),
                ("app/src/math/bits.axle", "pub struct Mask { pub v : i32 }\n"),
                (
                    "shapes/axle.toml",
                    "[package]\nname = \"shapes\"\nkind = \"lib\"\n",
                ),
                ("shapes/src/lib.axle", "pub use crate::round::Disc;\n"),
                ("shapes/src/round.axle", "pub struct Disc { pub r : f64 }\n"),
            ];
            for (path, text) in files {
                let file = folder.join(path);
                let parent = file.parent().expect("a file sits in a folder");
                fs::create_dir_all(parent).expect("create the folder");
                fs::write(file, text).expect("write the file");
            }
            Self { folder }
        }

        fn model(&self) -> ProjectModel {
            discover(&self.folder.join("app/src/main.axle"))
        }

        /// The end of the path `segments` leads to, and whether it is a file.
        fn leads_to(&self, segments: &[&str]) -> Option<(String, bool)> {
            let model = self.model();
            let place = model.place_of(&model.root, segments)?;
            let (path, is_file) = match place {
                ModulePlace::File(path) => (path, true),
                ModulePlace::Folder(path) => (path, false),
            };
            let name = path.file_name().expect("a name").to_string_lossy();
            Some((name.into_owned(), is_file))
        }
    }

    impl Drop for Workspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.folder);
        }
    }

    fn file(name: &str) -> Option<(String, bool)> {
        Some((name.to_string(), true))
    }

    #[test]
    fn test_place_of_reaches_modules_folders_and_dependencies() {
        let workspace = Workspace::create("reaches");
        assert_eq!(workspace.leads_to(&["crate"]), file("main.axle"));
        assert_eq!(
            workspace.leads_to(&["crate", "math"]),
            Some(("math".to_string(), false))
        );
        assert_eq!(
            workspace.leads_to(&["crate", "math", "bits"]),
            file("bits.axle")
        );
        assert_eq!(workspace.leads_to(&["shapes"]), file("lib.axle"));
        assert_eq!(workspace.leads_to(&["shapes", "round"]), file("round.axle"));
    }

    #[test]
    fn test_place_of_a_name_that_is_no_module_is_none() {
        let workspace = Workspace::create("none");
        for segments in [
            vec!["std", "io"],
            vec!["crate", "math", "bits", "Mask"],
            vec!["absent"],
            vec![],
        ] {
            assert_eq!(workspace.leads_to(&segments), None, "{segments:?}");
        }
    }

    #[test]
    fn test_shown_starts_at_the_folder_of_the_project() {
        let workspace = Workspace::create("shown");
        let model = workspace.model();
        let bits = model.root.join("math").join("bits.axle");
        let expected = Path::new("src").join("math").join("bits.axle");
        assert_eq!(model.shown(&bits), expected.display().to_string());

        let outside = workspace.folder.join("shapes/src/round.axle");
        let shown = model.shown(&outside);
        assert!(!shown.starts_with(r"\\?\"), "{shown}");
        assert!(shown.ends_with("round.axle"), "{shown}");
    }
}
