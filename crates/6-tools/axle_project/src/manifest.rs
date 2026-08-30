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
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The manifest file name expected at a project's root.
pub const MANIFEST_FILE: &str = "axle.toml";

/// A parsed `axle.toml`.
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
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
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

#[derive(Debug, Deserialize)]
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
pub struct WorkspaceSection {
    #[serde(default)]
    pub members: Vec<String>,
}

/// A dependency. Only path dependencies are modelled; the enum shape is
/// forward-compatible with git / registry sources.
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
        let text = std::fs::read_to_string(&path)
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
        let src = project_dir.join(crate::layout::SRC_DIR);
        let has_main = src.join(crate::layout::ENTRY_FILE).is_file();
        let has_lib = src.join(crate::layout::LIB_ENTRY_FILE).is_file();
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
            CrateKind::Lib => crate::layout::LIB_ENTRY_FILE,
            CrateKind::Bin => crate::layout::ENTRY_FILE,
        };
        project_dir.join(crate::layout::SRC_DIR).join(default)
    }

    /// Each dependency as `(name, src-root)`, where the source root is
    /// `<dep>/src`. The whole tree under each root is merged into the
    /// build, so `use <name>::Symbol;` resolves into it.
    pub fn dependency_roots(&self, project_dir: &Path) -> Vec<(String, PathBuf)> {
        let mut out = Vec::new();
        for (name, dep) in &self.dependencies {
            match dep {
                Dependency::Path { path, .. } => {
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
