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
//! # Targets this project promises to serve. Declaring one is a promise
//! # the port checks hold it to; leaving the list empty promises nothing.
//! targets = ["x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu"]
//!
//! [features]
//! wayland = false
//!
//! [dependencies]
//! mathx = { path = "../mathx" }
//!
//! # A port: one condition, and the directories that carry it. A crate
//! # with no `[port]` table has no port directories at all — nothing is
//! # reserved, so a `probes/linux/` is an ordinary directory.
//! [port.x11]
//! when = { os = "linux" }
//! dirs = ["x11", "posix", "alsa"]
//!
//! [link]
//! libs  = ["SDL2"]
//! paths = ["C:/SDL2/lib"]
//! ```

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::layout;

/// The manifest file name expected at a project's root.
pub const MANIFEST_FILE: &str = "axle.toml";

/// A parsed `axle.toml`.
///
/// No `deny_unknown_fields` here: an unknown top-level table is forward
/// compatibility (a manifest for a newer compiler). The nested tables deny an
/// unknown key, which is a typo for a setting the author meant to reach — an
/// error rather than a warning, since nothing here renders warnings.
#[derive(Debug, Deserialize)]
pub struct Manifest {
    pub package: Package,
    /// Present when this manifest also ties a set of member crates into
    /// one workspace. Members are compiled together; cross-crate `use`
    /// edges still come from each crate's own `[dependencies]`.
    #[serde(default)]
    pub workspace: Option<WorkspaceSection>,
    #[serde(default)]
    pub dependencies: BTreeMap<String, Dependency>,
    #[serde(default)]
    pub link: LinkSection,
    /// Source-formatter overrides (`axle fmt` / the LSP formatter). Every
    /// key is optional; an absent key falls back to the formatter's
    /// documented default. Plain optional data so this crate stays free of
    /// a dependency on `axle_fmt` — the drivers (CLI / LSP) convert it to
    /// an `axle_fmt::FmtConfig` at their own layer.
    #[serde(default)]
    pub fmt: FmtSection,
    /// Features this crate declares, with their default state. A `when`
    /// naming one that is absent here is a typo, and a typo there yields
    /// a port that is silently never active — so it is refused.
    #[serde(default)]
    pub features: BTreeMap<String, bool>,
    /// The `[port.<name>]` table: one condition and its directories.
    /// Empty is the norm — most crates are not ported anywhere.
    #[serde(default)]
    pub port: BTreeMap<String, PortSection>,
}

/// A value written once or as a list — `os = "linux"` and
/// `os = ["linux", "macos"]` are both natural, and forcing the list form
/// on the common case is the kind of ceremony a manifest should not ask
/// for.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum OneOrMany {
    /// `os = "linux"`
    One(String),
    /// `os = ["linux", "macos"]`
    Many(Vec<String>),
}

impl OneOrMany {
    /// The values, however they were written.
    pub fn into_vec(self) -> Vec<String> {
        match self {
            OneOrMany::One(v) => vec![v],
            OneOrMany::Many(v) => v,
        }
    }
}

/// A `when = { … }` table, as written. Every value is a string here and
/// is turned into a typed axis value by
/// [`ports`](crate::ports) — which is what lets the error name the port,
/// the axis and the offending word.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WhenSection {
    /// Operating systems this port applies to.
    #[serde(default)]
    pub os: Option<OneOrMany>,
    /// Architectures this port applies to.
    #[serde(default)]
    pub arch: Option<OneOrMany>,
    /// Features that must all be enabled for this port to apply.
    #[serde(default)]
    pub feature: Option<OneOrMany>,
}

/// One `[port.<name>]` entry.
///
/// A misspelled `when` would default to empty and apply everywhere.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PortSection {
    /// When this port is the active one.
    #[serde(default)]
    pub when: WhenSection,
    /// Directory names carrying this port's code, at any depth under
    /// `src/`. A port with none could never be selected, so it is
    /// refused rather than accepted and ignored.
    #[serde(default)]
    pub dirs: Vec<String>,
}

/// The `[fmt]` table of `axle.toml`. Mirrors `axle_fmt::FmtConfig`, but
/// every field is optional (an absent key uses the formatter default).
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FmtSection {
    /// Maximum line width before a breakable construct wraps.
    #[serde(default)]
    pub max_line_width: Option<usize>,
    /// Columns of indentation per nesting level.
    #[serde(default)]
    pub indent_width: Option<usize>,
    /// Indent with hard tabs instead of spaces.
    #[serde(default)]
    pub use_tabs: Option<bool>,
    /// Keep a construct's opening `{` on the same line (`true`) or move it
    /// to its own line (`false`).
    #[serde(default)]
    pub brace_on_same_line: Option<bool>,
    /// Emit a trailing comma on a broken brace-delimited list.
    #[serde(default)]
    pub trailing_comma: Option<bool>,
    /// Upper bound on consecutive blank lines preserved between items.
    #[serde(default)]
    pub max_blank_lines: Option<usize>,
    /// Column ceiling under which a single-statement `if` with no `else`
    /// stays on one line. `0` disables the rule.
    #[serde(default)]
    pub single_line_if_max_width: Option<usize>,
}

/// What a crate builds to.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CrateKind {
    /// An executable — has a `main` and links to a binary. The build's
    /// root crate is always a `bin`.
    #[default]
    Bin,
    /// A library — exports `pub` items for dependents to `use`, has no
    /// `main`, and is never the build's entry point.
    Lib,
}

/// The `[package]` table.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub name: String,
    /// Target triples this project promises to serve.
    ///
    /// The promise is what the port checks enforce: an incomplete port
    /// is an error only for a target named here. A project that declares
    /// none has promised nothing, and may carry a half-written port
    /// while it is being written — which is the only way to write one.
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default)]
    pub version: String,
    /// What the crate builds to. When omitted it is inferred from the
    /// source layout: `lib` if only `src/lib.axle` exists, else `bin`.
    #[serde(default)]
    pub kind: Option<CrateKind>,
    /// Entry source, relative to the project directory. Defaults to
    /// `src/main.axle` for a `bin` and `src/lib.axle` for a `lib`.
    #[serde(default)]
    pub entry: Option<String>,
}

/// The `[workspace]` table — the list of member crate directories,
/// relative to the manifest's directory.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceSection {
    #[serde(default)]
    pub members: Vec<String>,
}

/// A dependency. Only path dependencies are modelled; the enum shape is
/// forward-compatible with git / registry sources.
///
/// No `deny_unknown_fields`: through an untagged enum it would collapse into
/// serde's "data did not match any variant", losing the key name.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum Dependency {
    /// `name = { path = "../name", features = ["wayland"] }`
    Path {
        path: String,
        /// Features to turn **on** in that dependency.
        ///
        /// Enabling only, never disabling, and that asymmetry is what
        /// makes the request safe to union: two dependents asking for
        /// different features of one crate both get what they asked for,
        /// in any order, and neither takes something away from the
        /// other. A feature a dependency defaults to *on* is that
        /// crate's own decision about itself, and a dependent turning it
        /// off would be changing what the dependency means for everyone
        /// else in the build.
        #[serde(default)]
        features: Vec<String>,
    },
}

impl Dependency {
    /// Where the dependency's manifest lives, relative to the dependent.
    pub fn path(&self) -> &str {
        match self {
            Dependency::Path { path, .. } => path,
        }
    }

    /// The features this edge asks the dependency to enable.
    pub fn features(&self) -> &[String] {
        match self {
            Dependency::Path { features, .. } => features,
        }
    }
}

/// Native libraries to link and where to find them.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkSection {
    #[serde(default)]
    pub libs: Vec<String>,
    #[serde(default)]
    pub paths: Vec<String>,
}

#[cfg(test)]
impl Manifest {
    /// A minimal manifest, for tests about the tables around it.
    pub(crate) fn for_tests() -> Manifest {
        Manifest {
            package: Package {
                name: "test".into(),
                version: String::new(),
                targets: Vec::new(),
                kind: None,
                entry: None,
            },
            workspace: None,
            dependencies: BTreeMap::new(),
            link: LinkSection::default(),
            fmt: FmtSection::default(),
            features: BTreeMap::new(),
            port: BTreeMap::new(),
        }
    }
}

impl Manifest {
    /// Read and parse `<project_dir>/axle.toml`.
    pub fn load(project_dir: &Path) -> Result<Manifest, String> {
        let path = project_dir.join(MANIFEST_FILE);
        let text = fs::read_to_string(&path)
            .map_err(|e| format!("cannot read {}: {}", path.display(), e))?;
        toml::from_str(&text).map_err(|e| format!("{}: {}", path.display(), e))
    }

    /// The crate kind, inferred from the source layout when the manifest
    /// leaves `[package] kind` unset: `lib` when only `src/lib.axle`
    /// exists (no `src/main.axle`), otherwise `bin`.
    pub fn crate_kind(&self, project_dir: &Path) -> CrateKind {
        if let Some(kind) = self.package.kind {
            return kind;
        }
        let src = project_dir.join(layout::SRC_DIR);
        let has_main = src.join(layout::ENTRY_FILE).is_file();
        let has_lib = src.join(layout::LIB_ENTRY_FILE).is_file();
        if has_lib && !has_main {
            CrateKind::Lib
        } else {
            CrateKind::Bin
        }
    }

    /// The entry source file, resolved against `project_dir`. An explicit
    /// `[package] entry` wins; otherwise the default depends on the crate
    /// kind (`src/main.axle` for a `bin`, `src/lib.axle` for a `lib`).
    pub fn entry_path(&self, project_dir: &Path) -> PathBuf {
        if let Some(rel) = &self.package.entry {
            return project_dir.join(rel);
        }
        let default = match self.crate_kind(project_dir) {
            CrateKind::Lib => layout::LIB_ENTRY_FILE,
            CrateKind::Bin => layout::ENTRY_FILE,
        };
        project_dir.join(layout::SRC_DIR).join(default)
    }

    /// Each dependency as `(name, src-root)`, where the source root is
    /// `<dep>/src`. The whole tree under each root is merged into the
    /// build, so `use <name>::Symbol;` resolves into it.
    pub fn dependency_roots(&self, project_dir: &Path) -> Vec<(String, PathBuf)> {
        let mut out = Vec::new();
        for (name, dep) in &self.dependencies {
            match dep {
                Dependency::Path { path, .. } => {
                    out.push((name.clone(), project_dir.join(path).join(layout::SRC_DIR)));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use std::{env, fs, process};

    use super::*;

    /// A throwaway directory under the OS temp dir; the caller removes it.
    fn scratch(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("axle_manifest_{}_{}", process::id(), tag));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create scratch dir");
        dir
    }

    #[test]
    fn test_manifest_load_well_formed_manifest_still_loads() {
        let dir = scratch("happy");
        fs::write(
            dir.join(MANIFEST_FILE),
            "[package]\n\
             name = \"demo\"\n\
             version = \"0.1.0\"\n\
             \n\
             [fmt]\n\
             max_line_width = 100\n\
             \n\
             [port.win32]\n\
             when = { os = \"windows\" }\n\
             dirs = [\"win32\"]\n",
        )
        .expect("write manifest");

        let manifest = Manifest::load(&dir).expect("a well-formed manifest must load");
        assert_eq!(manifest.package.name, "demo");
        assert_eq!(manifest.fmt.max_line_width, Some(100));
        assert!(manifest.port.contains_key("win32"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_manifest_load_misspelled_fmt_key_names_it() {
        let dir = scratch("fmt_typo");
        fs::write(
            dir.join(MANIFEST_FILE),
            "[package]\n\
             name = \"demo\"\n\
             \n\
             [fmt]\n\
             max_line_with = 100\n",
        )
        .expect("write manifest");

        let err = Manifest::load(&dir).expect_err("an unknown [fmt] key must be refused");
        // Backtick-quoted so the expected-fields list cannot satisfy it.
        assert!(
            err.contains("`max_line_with`"),
            "the error must name the offending key, got: {err}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_manifest_load_misspelled_port_when_key_names_it() {
        let dir = scratch("port_typo");
        fs::write(
            dir.join(MANIFEST_FILE),
            "[package]\n\
             name = \"demo\"\n\
             \n\
             [port.x11]\n\
             whe = { os = \"linux\" }\n\
             dirs = [\"x11\"]\n",
        )
        .expect("write manifest");

        let err = Manifest::load(&dir).expect_err("an unknown [port.*] key must be refused");
        // Backtick-quoted: a bare `whe` is a substring of the expected `when`.
        assert!(
            err.contains("`whe`"),
            "the error must name the offending key, got: {err}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_manifest_load_misspelled_when_axis_names_it() {
        let dir = scratch("when_axis_typo");
        fs::write(
            dir.join(MANIFEST_FILE),
            "[package]\n\
             name = \"demo\"\n\
             \n\
             [port.x11]\n\
             when = { oss = \"linux\" }\n\
             dirs = [\"x11\"]\n",
        )
        .expect("write manifest");

        let err = Manifest::load(&dir).expect_err("an unknown `when` axis must be refused");
        assert!(
            err.contains("`oss`"),
            "the error must name the offending key, got: {err}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_manifest_load_misspelled_package_key_names_it() {
        let dir = scratch("package_typo");
        fs::write(
            dir.join(MANIFEST_FILE),
            "[package]\n\
             nme = \"demo\"\n",
        )
        .expect("write manifest");

        let err = Manifest::load(&dir).expect_err("an unknown `[package]` key must be refused");
        assert!(
            err.contains("`nme`"),
            "the error must name the offending key, got: {err}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_manifest_load_misspelled_workspace_key_names_it() {
        let dir = scratch("workspace_typo");
        fs::write(
            dir.join(MANIFEST_FILE),
            "[package]\n\
             name = \"demo\"\n\
             \n\
             [workspace]\n\
             member = [\"a\", \"b\"]\n",
        )
        .expect("write manifest");

        let err = Manifest::load(&dir).expect_err("an unknown `[workspace]` key must be refused");
        assert!(
            err.contains("`member`"),
            "the error must name the offending key, got: {err}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_manifest_load_misspelled_link_key_names_it() {
        let dir = scratch("link_typo");
        fs::write(
            dir.join(MANIFEST_FILE),
            "[package]\n\
             name = \"demo\"\n\
             \n\
             [link]\n\
             lib = [\"SDL2\"]\n",
        )
        .expect("write manifest");

        let err = Manifest::load(&dir).expect_err("an unknown `[link]` key must be refused");
        assert!(
            err.contains("`lib`"),
            "the error must name the offending key, got: {err}"
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
