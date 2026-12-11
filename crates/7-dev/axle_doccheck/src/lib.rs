//! Layer: L4 — Handlers — user entry points.
//! Depends on: nothing in-workspace.
//!
//! `axle_doccheck` — the watchdog for the documentation trees.
//!
//! The repository already guards its code with `tools/watchdogs/check_*.sh`.
//! The docs had no equivalent, and they carry claims that rot exactly the way
//! code does: a page cites `crates/2-sema/…/mod.rs:296`, the file is split,
//! and the citation now points at a blank line with nothing to notice it. This
//! crate is that gate.
//!
//! **What it checks, and what it deliberately does not.** Five reference
//! checks (links and their anchors, `§"…"` section references, repository
//! paths and line citations, closed-namespace symbols, Rust module paths), the
//! generated module inventories, plus two health readings (mesh, coverage).
//! Every check answers a question
//! *decidable from a closed set*: does this file exist, does this heading
//! exist, is `E0756` in the catalogue. Nothing here guesses at open sets —
//! a scanner that also verified every backticked Rust identifier would report
//! the great majority of spans, which are ordinary English prose, and a gate
//! that cries wolf is a gate somebody adds `|| true` to.
//!
//! Three trees are scanned: `docs/internal/` (the design source of truth) and
//! `docs/` (the user-facing tree), because CONV-035 makes them one duty, plus
//! `.claude/rules/`, which holds the authoritative watchdog list and so is the
//! one page with nobody to contradict a gate name that names nothing.

pub mod checks;
pub mod corpus;
pub mod coverage;
pub mod exceptions;
pub mod manifests;
pub mod mesh;
pub mod modules;
pub mod report;
pub mod rust_comments;
pub mod universe;
pub mod untracked;

use std::path::{Component, Path, PathBuf};

use corpus::Page;
use exceptions::Exceptions;
use modules::ModuleTree;
use report::Report;
use universe::Universe;
use untracked::Untracked;

/// What a run is pointed at.
pub struct Config {
    /// Repository root. Every path in the report is relative to it.
    pub repo: PathBuf,
    /// Documentation trees to scan, repository-relative. The first is the one
    /// the mesh and coverage readings describe — it is the source of truth,
    /// and the user tree is checked for broken references, not for shape.
    pub roots: Vec<String>,
    /// Trees of Rust sources whose **comments** are read as documentation.
    /// Disjoint from [`Self::roots`] even where the two name the same tree:
    /// this pass reads `.rs`, that one `.md`.
    ///
    /// A `//!` block cites the same things a page does — a repository path, a
    /// `file.rs:120` line, an `E0xxx`, a `tools/` or `crates/` script — and
    /// those rot the same way. Empty skips the Rust pass entirely.
    pub rust_roots: Vec<String>,
    /// The allowlist, repository-relative.
    pub exceptions: String,
    pub want_mesh: bool,
    pub want_coverage: bool,
}

impl Config {
    /// The defaults every invocation uses unless told otherwise.
    pub fn for_repo(repo: PathBuf) -> Self {
        Self {
            repo,
            roots: vec![
                "docs/internal".to_string(),
                "docs/public".to_string(),
                // The rules directory is the authoritative list of watchdogs,
                // so it is the one place where a gate name that names nothing
                // has nobody to contradict it: no other page agrees with it,
                // and its list is what a reader consults instead of `ls`.
                ".claude/rules".to_string(),
                // The routers: a skill or an agent file names the folders a
                // region owns and the modules that stamp a fact, and it is
                // read in place of the tree. No page cross-references one.
                ".claude/skills".to_string(),
                ".claude/agents".to_string(),
                // The crate READMEs. `crates` is named in `rust_roots` too, and
                // the two readings are disjoint: there the `.rs` comments, here
                // the `.md` beside them.
                "crates".to_string(),
                // The four top-level pages, for the reason `.claude/rules` is
                // here: they are read before anything else, so a path written
                // wrong in them is followed rather than checked.
                "CLAUDE.md".to_string(),
                "ARCHITECTURE.md".to_string(),
                "CONTRIBUTING.md".to_string(),
                "README.md".to_string(),
            ],
            rust_roots: vec!["crates".to_string()],
            exceptions: "tools/doccheck.toml".to_string(),
            want_mesh: false,
            want_coverage: false,
        }
    }
}

/// Everything the checks read: the corpus, the compiler's closed namespaces,
/// and the allowlist. Assembled once so a check is a pure function of it.
pub struct Scan {
    pub repo: PathBuf,
    pub pages: Vec<Page>,
    pub universe: Universe,
    /// Every workspace crate's modules and the names they define.
    pub modules: ModuleTree,
    pub exceptions: Exceptions,
    /// Repository-relative prefix of the tree the readings describe.
    pub primary_root: String,
    /// What git does not track — absent from every checkout but this one.
    pub untracked: Untracked,
}

impl Scan {
    /// Load the corpus and the namespaces for `cfg`.
    pub fn load(cfg: &Config) -> Self {
        let untracked = Untracked::load(&cfg.repo);
        let mut pages = Vec::new();
        for root in &cfg.roots {
            pages.extend(corpus::load_root(&cfg.repo, &cfg.repo.join(root)));
        }
        // Rust comments join the same corpus rather than getting a second
        // pipeline: the universe of closed namespaces, the exception file and
        // the checks are the same question asked of the same kind of
        // claim, and a second copy of any of them would be free to disagree.
        for root in &cfg.rust_roots {
            pages.extend(rust_comments::load_tree(&cfg.repo, &cfg.repo.join(root)));
        }
        // An untracked page is generated or local, and a CI checkout has none
        // of them: scanning one here would report what no other run can see.
        pages.retain(|p| !untracked.covers(&p.rel));
        Self {
            universe: Universe::scan(&cfg.repo),
            modules: ModuleTree::scan(&cfg.repo),
            exceptions: Exceptions::load(&cfg.repo.join(&cfg.exceptions)),
            primary_root: cfg.roots.first().cloned().unwrap_or_default(),
            repo: cfg.repo.clone(),
            pages,
            untracked,
        }
    }

    /// Whether `path` exists in the repository as any checkout of it has it:
    /// on disk, and tracked by git. See [`untracked`].
    pub fn exists(&self, path: &Path) -> bool {
        if !path.exists() {
            return false;
        }
        match path.strip_prefix(&self.repo) {
            Ok(rel) => !self.untracked.covers(&slash_separated(rel)),
            Err(_) => true,
        }
    }

    /// The pages of the primary tree, which the mesh and coverage describe.
    pub fn primary(&self) -> Vec<&Page> {
        self.pages
            .iter()
            .filter(|p| p.rel.starts_with(&self.primary_root))
            .collect()
    }
}

/// Run every check, plus whichever readings were asked for.
pub fn run(cfg: &Config) -> Report {
    let scan = Scan::load(cfg);
    let mut report = Report {
        pages_scanned: scan.pages.len(),
        universe_populated: scan.universe.is_populated() && scan.modules.is_populated(),
        exceptions_declared: scan.exceptions.len(),
        git_ran: scan.untracked.git_ran(),
        ..Report::default()
    };

    for check in [
        checks::links::check,
        checks::sections::check,
        checks::paths::check,
        checks::symbols::check,
        checks::module_paths::check,
        checks::inventory::check,
    ] {
        let (findings, examined) = check(&scan);
        report.findings.extend(findings);
        report.references_checked += examined;
    }
    report.findings.sort();

    if cfg.want_mesh {
        let primary = scan.primary();
        let root = index_of(&scan.primary_root);
        report.mesh = Some(mesh::Mesh::build(&primary, &root));
    }
    if cfg.want_coverage {
        report.coverage = Some(coverage::Coverage::measure(&scan.universe, &scan.primary()));
    }
    report.stale_exceptions = scan.exceptions.stale();
    report
}

/// `rel` with `/` between its components, the spelling git reports paths in on
/// every platform.
fn slash_separated(rel: &Path) -> String {
    rel.components()
        .filter_map(|c| match c {
            Component::Normal(part) => part.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// The entry page of a tree — its `README.md`, by convention.
fn index_of(root: &str) -> String {
    format!("{root}/README.md")
}

/// Walk up from `start` until a directory holding a workspace `Cargo.toml`
/// and a `.claude/` is found, so the tool works from any subdirectory.
pub fn find_repo_root(start: &Path) -> Option<PathBuf> {
    let mut here = start.to_path_buf();
    loop {
        if here.join("Cargo.toml").is_file() && here.join(".claude").is_dir() {
            return Some(here);
        }
        if !here.pop() {
            return None;
        }
    }
}
