//! The workspace's crate manifests, read once: which crates live under
//! `crates/`, as a Rust path spells each name (`-` → `_`), and what each one
//! depends on.
//!
//! One walk for every check that asks "which crates exist". Two walks answer
//! that question differently the moment one learns a rule the other lacks — a
//! directory to skip, a spelling to normalise — and a namespace check is then
//! judged against a different set of crates than the module tree it reports on.

use std::fs;
use std::path::{Path, PathBuf};

/// One `Cargo.toml` under `crates/`.
#[derive(Debug, Clone)]
pub struct CrateManifest {
    /// The directory holding the manifest.
    pub dir: PathBuf,
    /// `[package] name` as a path writes it; `None` for a manifest with no
    /// package (a virtual workspace root).
    pub name: Option<String>,
    /// Every dependency key, in every section that holds one, as a path
    /// writes it.
    pub dependencies: Vec<String>,
}

/// Every manifest under `repo/crates`, in path order. Build output and vendored
/// JavaScript are not the workspace, and are not walked.
pub fn workspace_manifests(repo: &Path) -> Vec<CrateManifest> {
    let mut paths = Vec::new();
    collect(&repo.join("crates"), &mut paths);
    paths.sort();
    paths.iter().filter_map(|path| read(path)).collect()
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
        if p.is_dir() && !matches!(name.as_deref(), Some("target" | "node_modules")) {
            collect(&p, out);
        } else if name.as_deref() == Some("Cargo.toml") {
            out.push(p);
        }
    }
}

fn read(path: &Path) -> Option<CrateManifest> {
    let value: toml::Value = toml::from_str(&fs::read_to_string(path).ok()?).ok()?;
    let name = value
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(toml::Value::as_str)
        .map(as_path_name);
    let sections = ["dependencies", "dev-dependencies", "build-dependencies"];
    let workspace = value.get("workspace");
    let dependencies = sections
        .iter()
        .filter_map(|s| value.get(s))
        .chain(
            sections
                .iter()
                .filter_map(|s| workspace.and_then(|w| w.get(s))),
        )
        .filter_map(toml::Value::as_table)
        .flat_map(|t| t.keys().map(|k| as_path_name(k)))
        .collect();
    Some(CrateManifest {
        dir: path.parent()?.to_path_buf(),
        name,
        dependencies,
    })
}

/// A crate name as a Rust path spells it.
fn as_path_name(name: &str) -> String {
    name.replace('-', "_")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_workspace_manifests_spell_names_as_a_path_writes_them() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let names: Vec<String> = workspace_manifests(&repo)
            .into_iter()
            .filter_map(|m| m.name)
            .collect();
        assert!(names.iter().any(|n| n == "axle_lsp"), "{names:?}");
        assert!(names.iter().all(|n| !n.contains('-')), "{names:?}");
    }
}
