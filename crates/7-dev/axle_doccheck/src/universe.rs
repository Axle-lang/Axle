//! The compiler entities a page is allowed to name, read out of the compiler.
//!
//! Only **closed** namespaces are collected — sets the source enumerates, so
//! that "not in the set" means "does not exist" rather than "my scanner did
//! not find it". That restraint is the design: a checker that also guessed at
//! open namespaces (every Rust `fn`, every field) would report the backticked
//! prose that is ordinary English, which is most of what a page contains, and
//! a noisy gate is a gate somebody turns off.
//!
//! Each set is derived from the file that *defines* it, never from a list kept
//! here. A hand-kept list is the same drift one level up.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;

use crate::manifests::workspace_manifests;

/// Everything a page may legitimately name, keyed by namespace.
#[derive(Debug, Default)]
pub struct Universe {
    /// `E0002`, `E0756`, … from the sema error catalogue.
    pub error_codes: BTreeSet<String>,
    /// `CONV-001` … from the conventions file.
    pub conv_ids: BTreeSet<String>,
    /// `check_layers.sh`, `before_done.sh`, `seed_corpus.sh`, … from
    /// `tools/` and `crates/`.
    ///
    /// Both trees, and the whole of each: a hook, a shared helper and a fuzz
    /// driver are cited by name exactly as a gate is, and a namespace narrower
    /// than the names it judges reports a real script as a phantom.
    pub scripts: BTreeSet<String>,
    /// `axle_sema`, `axle_codegen`, … from every crate manifest.
    pub crates: BTreeSet<String>,
    /// Sema analysis labels, from the `analysis!("…")` rows.
    pub analyses: BTreeSet<String>,
    /// Sema transform names, from `TransformsToggle`'s fields.
    pub transforms: BTreeSet<String>,
    /// `HirExprKind::Call`, … as the qualified `Enum::Variant`.
    pub hir_variants: BTreeSet<String>,
    /// Standard-library module stems (`text`, `math`, `libc`, …).
    pub stdlib_modules: BTreeSet<String>,
    /// The other namespaces an Axle program writes a path in: the stdlib's
    /// directories (`collections`, `io`) and the `target::` namespace sema
    /// resolves. A Rust path check must leave them alone.
    pub axle_namespaces: BTreeSet<String>,
}

impl Universe {
    /// Read every namespace out of the tree at `repo`.
    pub fn scan(repo: &Path) -> Self {
        Self {
            error_codes: from_pattern(
                repo,
                "crates/2-sema/axle_sema_core/src/error/code.rs",
                code_re(),
            ),
            conv_ids: from_pattern(repo, ".claude/rules/CONVENTIONS.md", conv_re()),
            scripts: shell_scripts(repo, &["tools", "crates"]),
            crates: crate_names(repo),
            analyses: tree_captures(&repo.join("crates/2-sema"), analysis_re()),
            transforms: toggle_fields(repo),
            hir_variants: hir_variants(repo),
            stdlib_modules: axle_stems(&repo.join("crates/5-stdlib/axle_stdlib/axle")),
            axle_namespaces: axle_namespaces(repo),
        }
    }

    /// Does `token` name something in a closed namespace, and is it there?
    ///
    /// `None` means the token belongs to no closed namespace — prose, a Rust
    /// path, an English word — and is deliberately not this tool's business.
    pub fn verdict(&self, token: &str) -> Option<Known> {
        let namespace = Namespace::of(token)?;
        let set = match namespace {
            Namespace::ErrorCode => &self.error_codes,
            Namespace::ConvId => &self.conv_ids,
            Namespace::Script => &self.scripts,
            Namespace::HirVariant => &self.hir_variants,
        };
        Some(Known {
            namespace,
            exists: set.contains(token),
        })
    }

    /// Non-vacuity: a run whose namespaces all came back empty proves nothing,
    /// and must not read as a clean result.
    pub fn is_populated(&self) -> bool {
        !self.error_codes.is_empty()
            && !self.conv_ids.is_empty()
            && !self.scripts.is_empty()
            && !self.crates.is_empty()
    }
}

/// The closed namespaces a backticked token can be recognised as, by shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Namespace {
    ErrorCode,
    ConvId,
    Script,
    HirVariant,
}

impl Namespace {
    /// The namespace a token's spelling places it in, if any.
    ///
    /// Shape alone decides, and every shape here is unambiguous: nothing that
    /// is not an error code is spelled `E0123`.
    ///
    /// An `axle_…` token is **not** among them, and the reason is worth stating
    /// because the set behind it looks closed and is not. That spelling is
    /// shared by at least five populations: the workspace crates, the symbols
    /// `axle_common::abi` declares, the *mangled* stdlib and crate exports
    /// (`__axle_stdlib_io_println`), the per-shape families a generator emits
    /// (`__axle_simd_fma_f32x4`), and the MCP tool names. The last two are
    /// unbounded by construction, so no enumeration can decide the token — and
    /// a page writes `axle_shared_free` for the symbol exported as
    /// `__axle_shared_free`, so even the bounded half needs the prefix tried
    /// both ways.
    ///
    /// Deciding the token against the two enumerable sets reports the other
    /// three: a tree with no mistake in it comes back with hundreds of
    /// findings, and a gate that cries wolf is a gate somebody turns off.
    /// Crates are verified through the paths that name them
    /// (`crates/2-sema/axle_sema/`), which is the stronger claim anyway.
    pub fn of(token: &str) -> Option<Self> {
        let by_shape = [
            (code_exact(), Namespace::ErrorCode),
            (conv_exact(), Namespace::ConvId),
            (script_exact(), Namespace::Script),
            (variant_exact(), Namespace::HirVariant),
        ];
        by_shape
            .into_iter()
            .find(|(re, _)| re.is_match(token))
            .map(|(_, ns)| ns)
    }

    /// Where a reader is pointed when the token is unknown.
    pub fn home(self) -> &'static str {
        match self {
            Namespace::ErrorCode => "crates/2-sema/axle_sema_core/src/error/code.rs",
            Namespace::ConvId => ".claude/rules/CONVENTIONS.md",
            Namespace::Script => "tools/ or crates/",
            Namespace::HirVariant => "crates/0-base/axle_hir/src/",
        }
    }
}

/// A token placed in a namespace, and whether that namespace holds it.
#[derive(Debug, Clone, Copy)]
pub struct Known {
    pub namespace: Namespace,
    pub exists: bool,
}

// ── extraction ──────────────────────────────────────────────────────

fn read(repo: &Path, rel: &str) -> String {
    fs::read_to_string(repo.join(rel)).unwrap_or_default()
}

fn from_pattern(repo: &Path, rel: &str, re: &Regex) -> BTreeSet<String> {
    re.find_iter(&read(repo, rel))
        .map(|m| m.as_str().to_string())
        .collect()
}

/// Every `.sh` under each of `trees`, recursively — `lib/test_boundary.sh`,
/// `hooks/before_done.sh` and `axle_fuzz/seed_corpus.sh` are cited by name
/// exactly as a top-level gate is.
fn shell_scripts(repo: &Path, trees: &[&str]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for tree in trees {
        collect_sh(&repo.join(tree), &mut out);
    }
    out
}

fn collect_sh(dir: &Path, out: &mut BTreeSet<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_sh(&p, out);
        } else if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
            if name.ends_with(".sh") {
                out.insert(name.to_string());
            }
        }
    }
}

fn axle_stems(dir: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            out.extend(axle_stems(&p));
        } else if p.extension().is_some_and(|x| x == "axle") {
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                out.insert(stem.to_string());
            }
        }
    }
    out
}

/// The stdlib's directory names, and the namespace
/// `hir_builder::expr::leaves::scoped_path` spells `TARGET_NAMESPACE`.
fn axle_namespaces(repo: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    axle_dirs(&repo.join("crates/5-stdlib/axle_stdlib/axle"), &mut out);
    let scoped =
        repo.join("crates/2-sema/axle_sema_lowering/src/hir_builder/expr/leaves/scoped_path.rs");
    let text = fs::read_to_string(scoped).unwrap_or_default();
    out.extend(
        target_namespace_re()
            .captures(&text)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string()),
    );
    out
}

fn axle_dirs(dir: &Path, out: &mut BTreeSet<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                out.insert(name.to_string());
            }
            axle_dirs(&p, out);
        }
    }
}

fn target_namespace_re() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| {
        Regex::new(r#"const TARGET_NAMESPACE: &str = "([a-z_]+)";"#)
            .expect("the pattern is a compile-time literal of this crate")
    })
}

fn crate_names(repo: &Path) -> BTreeSet<String> {
    workspace_manifests(repo)
        .into_iter()
        .filter_map(|m| m.name)
        .collect()
}

/// Every capture-1 of `re` over every `.rs` under `dir`.
fn tree_captures(dir: &Path, re: &Regex) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            out.extend(tree_captures(&p, re));
        } else if p.extension().is_some_and(|x| x == "rs") {
            let text = fs::read_to_string(&p).unwrap_or_default();
            out.extend(
                re.captures_iter(&text)
                    .filter_map(|c| c.get(1))
                    .map(|m| m.as_str().to_string()),
            );
        }
    }
    out
}

/// The transform names, read off `TransformsToggle`'s `pub … : bool` fields —
/// the table a new pass lights up in, so the set cannot lag behind the passes.
fn toggle_fields(repo: &Path) -> BTreeSet<String> {
    let text = read(
        repo,
        "crates/2-sema/axle_sema_passes/src/hir_passes/config.rs",
    );
    let Some(start) = text.find("pub struct TransformsToggle") else {
        return BTreeSet::new();
    };
    let body = &text[start..];
    let end = body.find("\n}").unwrap_or(body.len());
    field_re()
        .captures_iter(&body[..end])
        .filter_map(|c| c.get(1))
        .map(|m| m.as_str().to_string())
        .collect()
}

/// `HirExprKind::X` / `HirStmtKind::X`, qualified so a page's spelling of a
/// variant is checked against the enum it claims to come from.
fn hir_variants(repo: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (rel, enum_name) in [
        ("crates/0-base/axle_hir/src/expr/kind.rs", "HirExprKind"),
        ("crates/0-base/axle_hir/src/stmt/kind.rs", "HirStmtKind"),
    ] {
        let text = read(repo, rel);
        let Some(start) = text.find(&format!("pub enum {enum_name}")) else {
            continue;
        };
        let body = &text[start..];
        let end = body.find("\n}").unwrap_or(body.len());
        for c in variant_re().captures_iter(&body[..end]) {
            if let Some(m) = c.get(1) {
                out.insert(format!("{enum_name}::{}", m.as_str()));
            }
        }
    }
    out
}

// ── patterns ────────────────────────────────────────────────────────

/// Each pattern is a literal of this crate, compiled once. The `expect`
/// message names the invariant that makes the failure unreachable (CONV-022).
macro_rules! lazy_re {
    ($name:ident, $pat:expr) => {
        fn $name() -> &'static Regex {
            static CELL: OnceLock<Regex> = OnceLock::new();
            CELL.get_or_init(|| {
                Regex::new($pat).expect("the pattern is a compile-time literal of this crate")
            })
        }
    };
}

lazy_re!(code_re, r"E0\d{3}");
lazy_re!(conv_re, r"CONV-\d{3}");
lazy_re!(analysis_re, "analysis!\\(\\s*\"([a-z0-9_]+)\"");
lazy_re!(field_re, r"(?m)^\s{4}pub\s+([a-z0-9_]+)\s*:\s*bool");
lazy_re!(variant_re, r"(?m)^\s{4}([A-Z][A-Za-z0-9]*)\s*[,({]");
lazy_re!(code_exact, r"^E0\d{3}$");
lazy_re!(conv_exact, r"^CONV-\d{3}$");
lazy_re!(script_exact, r"^[a-z0-9_]+\.sh$");
lazy_re!(variant_exact, r"^Hir(Expr|Stmt)Kind::[A-Za-z0-9]+$");
