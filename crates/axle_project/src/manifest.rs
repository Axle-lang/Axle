//! `axle.toml` — the project manifest.
//!
//! A small, Cargo-shaped description of a project: its package, its
//! path-based dependencies, and the native libraries it links.
//!
//! ```toml
//! [package]
//! name = "demo"
//! version = "0.1.0"
//! # entry = "src/main.axle"   # the default
//!
//! [dependencies]
//! mathx = { path = "../mathx" }
//!
//! [link]
//! libs  = ["SDL2"]
//! paths = ["C:/SDL2/lib"]
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The manifest file name expected at a project's root.
pub const MANIFEST_FILE: &str = "axle.toml";

/// A parsed `axle.toml`.
#[derive(Debug, Deserialize)]
pub struct Manifest {
    pub package: Package,
    #[serde(default)]
    pub dependencies: BTreeMap<String, Dependency>,
    #[serde(default)]
    pub link: LinkSection,
}

#[derive(Debug, Deserialize)]
pub struct Package {
    pub name: String,
    #[serde(default)]
    pub version: String,
    /// Entry source, relative to the project directory. Defaults to
    /// `src/main.axle`.
    #[serde(default)]
    pub entry: Option<String>,
}

/// A dependency. Only path dependencies are modelled; the enum shape is
/// forward-compatible with git / registry sources.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum Dependency {
    /// `name = { path = "../name" }`
    Path { path: String },
}

/// Native libraries to link and where to find them.
#[derive(Debug, Default, Deserialize)]
pub struct LinkSection {
    #[serde(default)]
    pub libs: Vec<String>,
    #[serde(default)]
    pub paths: Vec<String>,
}

impl Manifest {
    /// Read and parse `<project_dir>/axle.toml`.
    pub fn load(project_dir: &Path) -> Result<Manifest, String> {
        let path = project_dir.join(MANIFEST_FILE);
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read {}: {}", path.display(), e))?;
        toml::from_str(&text).map_err(|e| format!("{}: {}", path.display(), e))
    }

    /// The entry source file, resolved against `project_dir`.
    pub fn entry_path(&self, project_dir: &Path) -> PathBuf {
        let rel = self
            .package
            .entry
            .clone()
            .unwrap_or_else(|| "src/main.axle".to_string());
        project_dir.join(rel)
    }

    /// Each dependency as `(name, src-root)`, where the source root is
    /// `<dep>/src`. The whole tree under each root is merged into the
    /// build, so `use <name>::Symbol;` resolves into it.
    pub fn dependency_roots(&self, project_dir: &Path) -> Vec<(String, PathBuf)> {
        let mut out = Vec::new();
        for (name, dep) in &self.dependencies {
            match dep {
                Dependency::Path { path } => {
                    out.push((
                        name.clone(),
                        project_dir.join(path).join(crate::layout::SRC_DIR),
                    ));
                }
            }
        }
        out
    }
}
