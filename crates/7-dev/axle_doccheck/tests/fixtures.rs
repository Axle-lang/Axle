//! A gate is tested or it is decoration.
//!
//! Every check here is run against a tree it **must reject** and one it
//! **must accept**. The pair is the only thing that distinguishes "this check
//! found nothing" from "this check looks for nothing", and a pattern written
//! against a shape the formatter does not produce reports the second while
//! reading as the first.
//!
//! The trees are built in a temporary directory rather than committed beside
//! this file: a fixture holding `crates/…/code.rs` inside the real
//! repository would be scanned by the repository's own watchdogs, and a file
//! written to be wrong would fail gates it was never addressed to.

use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use axle_doccheck::report::Rule;
use axle_doccheck::{run, Config};

/// A synthetic repository: enough compiler surface for the closed namespaces
/// to be populated, plus one documentation page under test.
struct Fixture {
    dir: TempDir,
}

impl Fixture {
    /// Build the tree with `page` as `docs/internal/README.md`.
    fn with_page(page: &str) -> Self {
        let dir = TempDir::new().expect("a temporary directory is available to the test runner");
        let root = dir.path();
        write(root, "Cargo.toml", "[workspace]\n");
        write(
            root,
            "crates/2-sema/axle_sema/Cargo.toml",
            "[package]\nname = \"axle_sema\"\n",
        );
        write(
            root,
            ".claude/rules/CONVENTIONS.md",
            "### CONV-001 — a real rule\n",
        );
        write(
            root,
            "crates/2-sema/axle_sema_core/src/error/code.rs",
            "pub enum ErrorCode {\n    E0002, // Undefined variable\n}\n",
        );
        write(
            root,
            "crates/0-base/axle_hir/src/expr/kind.rs",
            "pub enum HirExprKind {\n    Call(u32),\n}\n",
        );
        write(
            root,
            "crates/0-base/axle_hir/src/stmt/kind.rs",
            "pub enum HirStmtKind {\n    Return,\n}\n",
        );
        write(
            root,
            "crates/2-sema/axle_sema/src/lib.rs",
            "#[path = \"elsewhere/moved.rs\"]\npub mod moved;\n",
        );
        write(
            root,
            "crates/2-sema/axle_sema_lowering/Cargo.toml",
            "[package]\nname = \"axle_sema_lowering\"\n",
        );
        write(
            root,
            "crates/2-sema/axle_sema_lowering/src/lib.rs",
            "pub mod hir_builder;\n",
        );
        write(
            root,
            "crates/2-sema/axle_sema_lowering/src/hir_builder/mod.rs",
            "pub mod annotation;\npub mod generated;\npub fn lower() {}\n",
        );
        write(
            root,
            "crates/2-sema/axle_sema_lowering/src/hir_builder/annotation.rs",
            "pub fn read() {}\npub const LL_VEC_LOAD: u32 = 0;\npub struct Resolved;\n\
             impl Resolved { pub fn word(&self) {} }\n",
        );
        write(
            root,
            "crates/2-sema/axle_sema_lowering/src/hir_builder/generated.rs",
            "include!(concat!(env!(\"OUT_DIR\"), \"/table.rs\"));\n",
        );
        write(
            root,
            "crates/2-sema/axle_sema/src/elsewhere/moved.rs",
            "pub fn relocated() {}\n",
        );
        write(
            root,
            "crates/2-sema/axle_sema/build.rs",
            "#[path = \"build_modules/metadata.rs\"]\nmod metadata;\nfn main() {}\n",
        );
        write(
            root,
            "crates/2-sema/axle_sema/build_modules/metadata.rs",
            "pub fn carry() {}\n",
        );
        write(root, "tools/watchdogs/check_real_gate.sh", "#!/bin/sh\n");
        write(
            root,
            "docs/internal/other.md",
            "# Other\n\n## A Heading Here\n",
        );
        write(root, "docs/internal/README.md", page);
        Self { dir }
    }

    /// Run every check over the fixture, with no exception file.
    fn findings(&self) -> Vec<(Rule, String)> {
        let mut cfg = Config::for_repo(self.dir.path().to_path_buf());
        cfg.roots = vec!["docs/internal".to_string()];
        cfg.exceptions = "tools/doccheck.toml".to_string();
        run(&cfg)
            .findings
            .into_iter()
            .map(|f| (f.rule, f.wrote))
            .collect()
    }

    fn rejects(&self, rule: Rule) -> bool {
        self.findings().iter().any(|(r, _)| *r == rule)
    }
}

fn write(root: &Path, rel: &str, body: &str) {
    let p: PathBuf = root.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).expect("the fixture's parent directory is creatable");
    }
    fs::write(&p, body).expect("the fixture file is writable");
}

// ── dead-link ───────────────────────────────────────────────────────

#[test]
fn test_dead_link_rejects_a_target_that_does_not_exist() {
    let f = Fixture::with_page("See [the missing page](nowhere.md).\n");
    assert!(
        f.rejects(Rule::DeadLink),
        "a link to a non-existent file must be reported"
    );
}

#[test]
fn test_dead_link_accepts_a_target_that_exists() {
    let f = Fixture::with_page("See [the other page](other.md).\n");
    assert!(
        !f.rejects(Rule::DeadLink),
        "a link to a real file must not be reported"
    );
}

#[test]
fn test_dead_link_accepts_a_directory_target() {
    let f = Fixture::with_page("See [the tools](../../tools/).\n");
    assert!(
        !f.rejects(Rule::DeadLink),
        "a link to a directory that exists is a reference that works for a reader"
    );
}

// ── climbing-link ───────────────────────────────────────────────────

#[test]
fn test_climbing_link_rejects_a_dotted_chain_out_of_the_page_tree() {
    let f = Fixture::with_page("See [the tools](../../tools/).\n");
    assert!(
        f.rejects(Rule::ClimbingLink),
        "a link leaving its tree through `..` must be reported"
    );
}

#[test]
fn test_climbing_link_accepts_the_same_target_written_from_the_root() {
    let f = Fixture::with_page("See [the tools](/tools/).\n");
    assert!(
        !f.rejects(Rule::ClimbingLink) && !f.rejects(Rule::DeadLink),
        "a root-anchored link to a directory that exists is the accepted form"
    );
}

#[test]
fn test_climbing_link_accepts_a_relative_link_between_pages_of_one_tree() {
    let f = Fixture::with_page("See [the other page](../internal/other.md).\n");
    assert!(
        !f.rejects(Rule::ClimbingLink),
        "two pages of one tree link each other relatively"
    );
}

#[test]
fn test_dead_link_rejects_a_root_anchored_target_that_does_not_exist() {
    let f = Fixture::with_page("See [nothing](/tools/nowhere.md).\n");
    assert!(
        f.rejects(Rule::DeadLink),
        "a root-anchored link is resolved, not waved through"
    );
}

/// The measured false positive that shaped the whole corpus design: over raw
/// text, Axle's array syntax reads as a markdown link.
#[test]
fn test_dead_link_ignores_an_expression_inside_an_inline_code_span() {
    let f = Fixture::with_page("The buffer `i32[100](42)` is fixed.\n");
    assert!(
        !f.rejects(Rule::DeadLink),
        "`i32[100](42)` is an Axle expression inside a code span, not a link to `42`"
    );
}

#[test]
fn test_dead_link_ignores_an_expression_inside_a_fenced_block() {
    let f = Fixture::with_page("Example:\n\n```axle\nlet buf : i32[16] = i32[16](0);\n```\n");
    assert!(
        !f.rejects(Rule::DeadLink),
        "a fenced block is blanked whole, so its body cannot read as a link"
    );
}

/// A fence is a fence wherever its line starts: inside a list item it is
/// always indented. Anchoring the opener at column zero leaves the body
/// standing in the prose, which is where the link-shaped expression lives.
#[test]
fn test_dead_link_ignores_an_expression_inside_an_indented_fenced_block() {
    let f = Fixture::with_page(
        "1. Example:\n\n   ```axle\n   var buf : i32[16] = i32[16](0);\n   ```\n",
    );
    assert!(
        !f.rejects(Rule::DeadLink),
        "an indented fenced block is blanked whole, exactly like a flush one"
    );
}

// ── dead-section ────────────────────────────────────────────────────

/// A second page, so a `§"…"` reference can be pointed at a page other than
/// the one carrying it — which is the whole shape the check exists for.
impl Fixture {
    fn also(&self, rel: &str, body: &str) {
        write(self.dir.path(), rel, body);
    }
}

#[test]
fn test_dead_section_rejects_a_reference_to_a_section_the_page_lacks() {
    let f = Fixture::with_page("See [the other page](other.md) §\"Nowhere At All\".\n");
    f.also("docs/internal/other.md", "## A Real Section\n");
    assert!(
        f.rejects(Rule::DeadSection),
        "a reference naming a section no candidate page carries must be reported"
    );
}

#[test]
fn test_dead_section_accepts_a_reference_to_a_heading_of_a_linked_page() {
    let f = Fixture::with_page("See [the other page](other.md) §\"A Real Section\".\n");
    f.also("docs/internal/other.md", "## A Real Section\n");
    assert!(
        !f.rejects(Rule::DeadSection),
        "a section named on the linked page resolves"
    );
}

/// The corpus quotes the head of a title and drops the tail, so equality is
/// the wrong comparison: `§"Execution model"` names `## Execution model: one
/// event loop per thread`.
#[test]
fn test_dead_section_accepts_a_reference_that_quotes_the_head_of_a_title() {
    let f = Fixture::with_page("See §\"Execution model\".\n\n## Execution model: one loop\n");
    assert!(
        !f.rejects(Rule::DeadSection),
        "the reference quotes the head of the heading and drops its tail"
    );
}

/// A title written as inline code keeps its words: a heading read from the
/// prose view would arrive with `` `Fma` `` blanked to spaces and `§"Fma"`
/// would name nothing.
#[test]
fn test_dead_section_accepts_a_reference_to_a_title_written_as_inline_code() {
    let f = Fixture::with_page("See §\"Fma\".\n\n## `Fma` — `a.fma(b, c)`\n");
    assert!(
        !f.rejects(Rule::DeadSection),
        "a heading's own inline code is part of the section it names"
    );
}

/// The reference's own text is read from the raw view too: a title quoted in
/// full carries its inline code, and the prose view would have dropped it.
#[test]
fn test_dead_section_accepts_a_reference_quoting_a_title_with_its_inline_code() {
    let f = Fixture::with_page(
        "See §\"A native `@link(symbol = s)` import\".\n\n## A native `@link(symbol = s)` import\n",
    );
    assert!(
        !f.rejects(Rule::DeadSection),
        "the reference quotes the title as the heading spells it, inline code and all"
    );
}

/// A bold lead-in anchors a section here exactly as a heading does — several
/// pages mark a sub-topic that way inside a longer section.
#[test]
fn test_dead_section_accepts_a_reference_to_a_bold_lead_in() {
    let f = Fixture::with_page("See §\"Two peeks\".\n\n**Two peeks, one per question.** Both.\n");
    assert!(
        !f.rejects(Rule::DeadSection),
        "a bold lead-in opens a section a reference may name"
    );
}

/// A link that carries a fragment still links to its page. A checker that
/// joined `other.md#anchor` onto the directory would find no candidate there
/// and report a reference the page it names does carry.
#[test]
fn test_dead_section_accepts_a_reference_beside_a_link_carrying_a_fragment() {
    let f =
        Fixture::with_page("See [a part of it](other.md#a-real-section) §\"A Real Section\".\n");
    f.also("docs/internal/other.md", "## A Real Section\n");
    assert!(
        !f.rejects(Rule::DeadSection),
        "the fragment is dropped and the link still names the page holding the section"
    );
}

/// Resolving against the page carrying the reference *or* against a page its
/// paragraph links to is what keeps an own-page reference from being reported
/// merely because the same sentence links elsewhere.
#[test]
fn test_dead_section_accepts_an_own_page_reference_beside_an_unrelated_link() {
    let f = Fixture::with_page(
        "See [the other page](other.md) and §\"Here At Home\".\n\n## Here At Home\n",
    );
    f.also("docs/internal/other.md", "## Somewhere Else\n");
    assert!(
        !f.rejects(Rule::DeadSection),
        "the section is on the page carrying the reference, not on the linked one"
    );
}

/// Reference-style links are a second syntax reaching the same targets, and a
/// checker that only understood the inline form would be silent over them.
#[test]
fn test_dead_link_rejects_a_reference_style_definition_that_does_not_exist() {
    let f = Fixture::with_page("See [the page][p].\n\n[p]: nowhere.md\n");
    assert!(
        f.rejects(Rule::DeadLink),
        "a reference definition is a link target like any other"
    );
}

#[test]
fn test_dead_link_accepts_a_reference_style_definition_that_exists() {
    let f = Fixture::with_page("See [the page][p].\n\n[p]: other.md\n");
    assert!(!f.rejects(Rule::DeadLink), "`other.md` is in the fixture");
}

// ── dead-anchor ─────────────────────────────────────────────────────

/// A same-page anchor resolves against the writing page's own headings, and
/// nothing else — the branch a target with an empty path half takes.
#[test]
fn test_dead_anchor_rejects_a_same_page_anchor_the_page_does_not_carry() {
    let f = Fixture::with_page("# Title\n\nSee [above](#no-such-heading).\n");
    assert!(
        f.rejects(Rule::DeadAnchor),
        "a same-page anchor with no matching heading must be reported"
    );
}

#[test]
fn test_dead_anchor_accepts_a_same_page_anchor_the_page_carries() {
    let f = Fixture::with_page("# Title\n\nSee [above](#title).\n");
    assert!(
        !f.rejects(Rule::DeadAnchor),
        "the page's own `# Title` slugs to `title`"
    );
}

#[test]
fn test_dead_anchor_rejects_a_heading_the_target_page_does_not_carry() {
    let f = Fixture::with_page("See [there](other.md#no-such-heading).\n");
    assert!(
        f.rejects(Rule::DeadAnchor),
        "an anchor with no matching heading must be reported"
    );
}

#[test]
fn test_dead_anchor_accepts_a_heading_the_target_page_carries() {
    let f = Fixture::with_page("See [there](other.md#a-heading-here).\n");
    assert!(
        !f.rejects(Rule::DeadAnchor),
        "the heading `A Heading Here` slugs to `a-heading-here`"
    );
}

// ── dead-path ───────────────────────────────────────────────────────

#[test]
fn test_dead_path_rejects_a_backticked_path_that_does_not_exist() {
    let f = Fixture::with_page("It lives in `crates/2-sema/axle_sema/src/nope.rs`.\n");
    assert!(
        f.rejects(Rule::DeadPath),
        "a backticked repository path that does not exist must be reported"
    );
}

#[test]
fn test_dead_path_accepts_a_backticked_path_that_exists() {
    let f = Fixture::with_page("It lives in `crates/2-sema/axle_sema_core/src/error/code.rs`.\n");
    assert!(
        !f.rejects(Rule::DeadPath),
        "a real path must not be reported"
    );
}

#[test]
fn test_dead_path_accepts_a_path_shape_carrying_a_placeholder() {
    let f = Fixture::with_page("Read `docs/internal/<area>/README.md` first.\n");
    assert!(
        !f.rejects(Rule::DeadPath),
        "a placeholder names a family of files, and reporting it would drive the shapes out of the docs"
    );
}

#[test]
fn test_dead_path_rejects_a_brace_list_naming_a_folder_that_does_not_exist() {
    let f = Fixture::with_page("It owns `crates/2-sema/axle_sema_core/src/{error, nowhere}`.\n");
    assert!(
        f.rejects(Rule::DeadPath),
        "each alternative of a brace list claims a path, and one of these is dead"
    );
}

#[test]
fn test_dead_path_accepts_a_brace_list_whose_every_alternative_exists() {
    let f = Fixture::with_page("It owns `crates/0-base/axle_hir/src/{expr, stmt}`.\n");
    assert!(
        !f.rejects(Rule::DeadPath),
        "a list of real siblings must not be reported"
    );
}

#[test]
fn test_dead_path_accepts_a_brace_list_left_open() {
    let f = Fixture::with_page("It owns `crates/2-sema/axle_sema_core/src/{error, …}`.\n");
    assert!(
        !f.rejects(Rule::DeadPath),
        "the ellipsis names the siblings the page did not write out, which is no claim"
    );
}

#[test]
fn test_dead_path_accepts_a_braced_variable() {
    let f = Fixture::with_page("A sample lives at `tests/samples/{family}/main.axle`.\n");
    assert!(
        !f.rejects(Rule::DeadPath),
        "one name in braces is a variable, and the span is a shape"
    );
}

#[test]
fn test_dead_path_accepts_a_path_with_a_symbol_suffix() {
    let f =
        Fixture::with_page("See `crates/2-sema/axle_sema_core/src/error/code.rs::ErrorCode`.\n");
    assert!(
        !f.rejects(Rule::DeadPath),
        "the file half is checkable and real; the item half is an open set"
    );
}

/// Turn the fixture into a git checkout ignoring `pattern`, with every file not
/// ignored in the index — what a fresh checkout of the tree would have. A path
/// that exists on disk but is ignored, or is written after this, is one such a
/// checkout lacks.
fn checkout_ignoring(root: &Path, pattern: &str) {
    write(root, ".gitignore", &format!("{pattern}\n"));
    for args in [&["init", "-q"][..], &["add", "-A"][..]] {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .status()
            .expect("git is on the PATH of the test runner");
        assert!(status.success(), "git {args:?} must succeed in the fixture");
    }
}

#[test]
fn test_dead_path_rejects_a_path_git_ignores_even_when_it_exists() {
    let f = Fixture::with_page("Generated into `docs/generated/index.json`.\n");
    write(f.dir.path(), "docs/generated/index.json", "{}\n");
    checkout_ignoring(f.dir.path(), "docs/generated/");
    assert!(
        f.rejects(Rule::DeadPath),
        "an ignored file exists only on the machine that generated it, so a reference to it must fail here as it fails in CI"
    );
}

#[test]
fn test_dead_path_accepts_a_path_in_the_index() {
    let f = Fixture::with_page("Written to `docs/generated/index.json`.\n");
    write(f.dir.path(), "docs/generated/index.json", "{}\n");
    checkout_ignoring(f.dir.path(), "target/");
    assert!(
        !f.rejects(Rule::DeadPath),
        "a file added but not yet committed is in every checkout of the commit about to be made, and must resolve"
    );
}

#[test]
fn test_dead_path_rejects_a_path_nobody_added() {
    let f = Fixture::with_page("Written to `docs/generated/index.json`.\n");
    checkout_ignoring(f.dir.path(), "target/");
    write(f.dir.path(), "docs/generated/index.json", "{}\n");
    assert!(
        f.rejects(Rule::DeadPath),
        "a file on this disk that git does not track is absent from every other checkout"
    );
}

#[test]
fn test_dead_path_accepts_a_rootless_source_path_found_under_a_tracked_directory() {
    let f = Fixture::with_page(
        "The pool lives in `concurrency/frame_pool.rs`.
",
    );
    write(
        f.dir.path(),
        "crates/4-runtime/axle_runtime/src/concurrency/frame_pool.rs",
        "//! pool
",
    );
    checkout_ignoring(f.dir.path(), "target/");
    assert!(
        !f.rejects(Rule::DeadPath),
        "a source path written from inside a tree names a file somewhere in the repository"
    );
}

#[test]
fn test_dead_path_rejects_a_rootless_source_path_found_only_in_an_untracked_tree() {
    let f = Fixture::with_page(
        "The pool lives in `concurrency/frame_pool.rs`.
",
    );
    checkout_ignoring(f.dir.path(), "target/");
    write(
        f.dir.path(),
        ".claude/worktrees/agent/crates/4-runtime/axle_runtime/src/concurrency/frame_pool.rs",
        "//! a copy no other checkout has
",
    );
    assert!(
        f.rejects(Rule::DeadPath),
        "an agent's worktree is a copy of the repository on this disk only; a path it alone holds is absent everywhere else"
    );
}

#[test]
fn test_dead_path_rejects_a_rootless_source_path_found_nowhere() {
    let f = Fixture::with_page(
        "The pool lives in `concurrency/frame_pool.rs`.
",
    );
    checkout_ignoring(f.dir.path(), "target/");
    assert!(f.rejects(Rule::DeadPath));
}

// ── dead-line-ref ───────────────────────────────────────────────────

#[test]
fn test_dead_line_ref_rejects_a_line_past_the_end_of_the_file() {
    let f = Fixture::with_page("See `crates/2-sema/axle_sema_core/src/error/code.rs:9000`.\n");
    assert!(
        f.rejects(Rule::DeadLineRef),
        "a citation past the end of the file must be reported"
    );
}

#[test]
fn test_dead_line_ref_accepts_a_line_the_file_reaches() {
    let f = Fixture::with_page("See `crates/2-sema/axle_sema_core/src/error/code.rs:2`.\n");
    assert!(
        !f.rejects(Rule::DeadLineRef),
        "line 2 of a three-line file exists"
    );
}

// ── unknown-symbol ──────────────────────────────────────────────────

#[test]
fn test_unknown_symbol_rejects_an_error_code_the_catalogue_does_not_declare() {
    let f = Fixture::with_page("This raises `E0999`.\n");
    assert!(
        f.rejects(Rule::UnknownSymbol),
        "an unallocated error code must be reported"
    );
}

#[test]
fn test_unknown_symbol_accepts_an_error_code_the_catalogue_declares() {
    let f = Fixture::with_page("This raises `E0002`.\n");
    assert!(
        !f.rejects(Rule::UnknownSymbol),
        "`E0002` is in the fixture's catalogue"
    );
}

#[test]
fn test_unknown_symbol_rejects_a_watchdog_that_does_not_exist() {
    let f = Fixture::with_page("Enforced by `check_imaginary.sh`.\n");
    assert!(
        f.rejects(Rule::UnknownSymbol),
        "a watchdog nothing declares must be reported"
    );
}

#[test]
fn test_unknown_symbol_accepts_a_watchdog_that_exists() {
    let f = Fixture::with_page("Enforced by `check_real_gate.sh`.\n");
    assert!(
        !f.rejects(Rule::UnknownSymbol),
        "`check_real_gate.sh` is in the fixture's watchdog directory"
    );
}

#[test]
fn test_unknown_symbol_rejects_a_hir_variant_the_enum_does_not_carry() {
    let f = Fixture::with_page("Handled as `HirExprKind::Imaginary`.\n");
    assert!(
        f.rejects(Rule::UnknownSymbol),
        "a variant the enum does not carry must be reported"
    );
}

#[test]
fn test_unknown_symbol_accepts_a_hir_variant_the_enum_carries() {
    let f = Fixture::with_page("Handled as `HirExprKind::Call`.\n");
    assert!(
        !f.rejects(Rule::UnknownSymbol),
        "`Call` is a variant of the fixture's `HirExprKind`"
    );
}

/// The runtime ABI family shares a crate's spelling, and the memory pages
/// write it constantly. Matching mid-word made 527 findings over a tree with
/// no mistake in it.
#[test]
fn test_unknown_symbol_ignores_a_name_embedded_in_a_longer_identifier() {
    let f = Fixture::with_page("The runtime exports `__axle_shared_free` and `v.shuffle(idx)`.\n");
    assert!(
        !f.rejects(Rule::UnknownSymbol),
        "neither `axle_shared_free` nor `v.sh` is a claim — both are fragments of longer names"
    );
}

// ── the exception file ──────────────────────────────────────────────

#[test]
fn test_an_exception_silences_the_finding_it_names() {
    let f = Fixture::with_page("See [the missing page](nowhere.md).\n");
    write(
        f.dir.path(),
        "tools/doccheck.toml",
        "[[allow]]\nrule = \"dead-link\"\nvalue = \"nowhere.md\"\nwhy = \"a test\"\n",
    );
    assert!(
        !f.rejects(Rule::DeadLink),
        "an exception naming the reference must silence it"
    );
}

#[test]
fn test_an_exception_that_silences_nothing_is_reported_as_stale() {
    let f = Fixture::with_page("Nothing is broken here.\n");
    write(
        f.dir.path(),
        "tools/doccheck.toml",
        "[[allow]]\nrule = \"dead-link\"\nvalue = \"long-since-fixed.md\"\nwhy = \"a test\"\n",
    );
    let mut cfg = Config::for_repo(f.dir.path().to_path_buf());
    cfg.roots = vec!["docs/internal".to_string()];
    let report = run(&cfg);
    assert!(
        !report.stale_exceptions.is_empty(),
        "an entry that no longer silences anything must be reported, or the file rots into a list nobody dares touch"
    );
    assert!(
        !report.is_clean(),
        "a stale exception fails the run like a broken reference does"
    );
}

#[test]
fn test_an_exception_naming_an_unknown_rule_is_reported() {
    let f = Fixture::with_page("Nothing is broken here.\n");
    write(
        f.dir.path(),
        "tools/doccheck.toml",
        "[[allow]]\nrule = \"dead-lnik\"\nvalue = \"x\"\nwhy = \"a typo\"\n",
    );
    let mut cfg = Config::for_repo(f.dir.path().to_path_buf());
    cfg.roots = vec!["docs/internal".to_string()];
    assert!(
        !run(&cfg).stale_exceptions.is_empty(),
        "a misspelled rule silences nothing while looking like it does"
    );
}

/// The trailing `*` form, which `tools/doccheck.toml` relies on for the
/// generated stdlib reference routes: the live allowlist depends on this
/// syntax, so the test pins it.
#[test]
fn test_an_exception_glob_silences_the_class_it_names() {
    let f = Fixture::with_page("See [a route](./generated/io.md).\n");
    write(
        f.dir.path(),
        "tools/doccheck.toml",
        "[[allow]]\nrule = \"dead-link\"\nvalue = \"./generated/*\"\nwhy = \"a test\"\n",
    );
    assert!(
        !f.rejects(Rule::DeadLink),
        "a prefix entry must silence every reference under it"
    );
}

#[test]
fn test_an_exception_glob_does_not_silence_outside_its_prefix() {
    let f = Fixture::with_page("See [a route](./elsewhere/io.md).\n");
    write(
        f.dir.path(),
        "tools/doccheck.toml",
        "[[allow]]\nrule = \"dead-link\"\nvalue = \"./generated/*\"\nwhy = \"a test\"\n",
    );
    assert!(
        f.rejects(Rule::DeadLink),
        "a prefix entry must not reach a reference that does not carry it"
    );
}

/// A file that exists and does not parse carries no entry at all, which is
/// indistinguishable from an empty allowlist unless the failure is said out
/// loud — and every finding it meant to silence comes back at once.
#[test]
fn test_an_unparseable_exception_file_is_reported() {
    let f = Fixture::with_page("Nothing is broken here.\n");
    write(
        f.dir.path(),
        "tools/doccheck.toml",
        "[[allow]\nrule = broken\n",
    );
    let mut cfg = Config::for_repo(f.dir.path().to_path_buf());
    cfg.roots = vec!["docs/internal".to_string()];
    let report = run(&cfg);
    assert!(
        !report.stale_exceptions.is_empty(),
        "an allowlist that silences nothing because it did not parse must say so"
    );
    assert!(!report.is_clean(), "and it must fail the run");
}

// ── non-vacuity ─────────────────────────────────────────────────────

#[test]
fn test_a_run_over_an_empty_tree_reports_scanning_nothing() {
    let dir = TempDir::new().expect("a temporary directory is available to the test runner");
    let mut cfg = Config::for_repo(dir.path().to_path_buf());
    cfg.roots = vec!["docs/internal".to_string()];
    let report = run(&cfg);
    assert_eq!(report.pages_scanned, 0);
    assert!(
        report.render().contains("NOTHING SCANNED"),
        "a run that proved nothing must say so rather than reading as a clean tree"
    );
    assert!(
        !report.is_clean(),
        "a run that decided nothing must exit non-zero, or a renamed root turns \
         the gate green by blinding it"
    );
}

/// The other half of vacuity: pages were read, but the compiler's closed
/// namespaces came back empty, so every symbol was decided against nothing.
#[test]
fn test_a_run_over_an_empty_universe_is_not_clean() {
    let dir = TempDir::new().expect("a temporary directory is available to the test runner");
    write(dir.path(), "Cargo.toml", "[workspace]\n");
    write(dir.path(), "docs/internal/other.md", "# Other\n");
    write(
        dir.path(),
        "docs/internal/README.md",
        "See [the other page](other.md).\n",
    );
    let mut cfg = Config::for_repo(dir.path().to_path_buf());
    cfg.roots = vec!["docs/internal".to_string()];
    let report = run(&cfg);
    assert!(report.pages_scanned > 0 && report.references_checked > 0);
    assert!(
        !report.universe_populated,
        "no catalogue, no conventions file, no watchdog, no manifest"
    );
    assert!(
        !report.is_clean(),
        "a universe that came back empty proves nothing about any symbol"
    );
}

#[test]
fn test_the_repository_itself_has_no_broken_reference() {
    let Some(repo) = axle_doccheck::find_repo_root(Path::new(env!("CARGO_MANIFEST_DIR"))) else {
        panic!("the crate must sit inside the repository it checks");
    };
    let report = run(&Config::for_repo(repo));
    assert!(
        report.pages_scanned > 100,
        "the corpus decoded to almost nothing — the assertion below would pass by checking nothing"
    );
    assert!(
        report.is_clean(),
        "the documentation trees carry a broken reference:\n{}",
        report.render()
    );
}

// ── Rust comments are documentation, and only the comments are ────────────

/// A tree whose only page is one Rust file carrying `comment` at the top.
///
/// The markdown root is left empty, so every finding comes from the `.rs` and
/// a green result cannot be the markdown tree's.
fn rust_fixture(rel: &str, source: &str) -> TempDir {
    let dir = TempDir::new().expect("a temporary directory is available to the test runner");
    let root = dir.path();
    write(root, "Cargo.toml", "[workspace]\n");
    write(
        root,
        "crates/2-sema/axle_sema/Cargo.toml",
        "[package]\nname = \"axle_sema\"\n",
    );
    write(
        root,
        ".claude/rules/CONVENTIONS.md",
        "### CONV-001 — a real rule\n",
    );
    write(
        root,
        "crates/2-sema/axle_sema_core/src/error/code.rs",
        "pub enum ErrorCode {\n    E0002, // Undefined variable\n}\n",
    );
    write(root, "tools/watchdogs/check_real_gate.sh", "#!/bin/sh\n");
    write(root, "docs/internal/README.md", "# Docs\n");
    write(root, rel, source);
    dir
}

fn rust_findings(dir: &TempDir) -> Vec<(Rule, String)> {
    let mut cfg = Config::for_repo(dir.path().to_path_buf());
    cfg.roots = vec!["docs/internal".to_string()];
    cfg.exceptions = "tools/doccheck.toml".to_string();
    run(&cfg)
        .findings
        .into_iter()
        .map(|f| (f.rule, f.wrote))
        .collect()
}

#[test]
fn test_a_dead_path_in_a_doc_comment_is_reported() {
    let d = rust_fixture(
        "crates/2-sema/axle_sema/src/lower.rs",
        "//! The plan lives in `crates/2-sema/axle_sema/src/nowhere.rs`.\n\npub fn f() {}\n",
    );
    assert!(
        rust_findings(&d)
            .iter()
            .any(|(r, w)| *r == Rule::DeadPath && w == "crates/2-sema/axle_sema/src/nowhere.rs"),
        "a comment citing a file that does not exist is a claim that does not hold"
    );
}

#[test]
fn test_a_retired_gate_named_in_a_comment_is_reported() {
    let d = rust_fixture(
        "crates/2-sema/axle_sema/src/lower.rs",
        "/// Held by `check_imaginary.sh`.\npub fn f() {}\n",
    );
    assert!(
        rust_findings(&d)
            .iter()
            .any(|(r, w)| *r == Rule::UnknownSymbol && w == "check_imaginary.sh"),
        "retiring a gate must not leave the comments citing it"
    );
}

/// The property that makes reading Rust files safe at all: the checks see the
/// comments and nothing else. This crate's own fixtures write gate names and
/// repository paths as *test data*, and reporting those would be reporting the
/// tests for testing.
#[test]
fn test_the_same_text_in_a_string_literal_is_not_a_citation() {
    let d = rust_fixture(
        "crates/2-sema/axle_sema/src/lower.rs",
        r##"
pub fn f() -> &'static str {
    let _ = "Enforced by `check_imaginary.sh`.";
    let _ = r#"It lives in `crates/2-sema/axle_sema/src/nowhere.rs`."#;
    "ok"
}
"##,
    );
    assert!(
        rust_findings(&d).is_empty(),
        "a string is data; only a comment is a claim: {:?}",
        rust_findings(&d)
    );
}

/// `cargo doc` resolves an intra-doc link and warns on a broken one. Checking
/// it here would be a second authority free to disagree with the compiler
/// about the same claim.
#[test]
fn test_an_intra_doc_link_is_left_to_rustdoc() {
    let d = rust_fixture(
        "crates/2-sema/axle_sema/src/lower.rs",
        "/// See [`Self::seal`] and [`raw`](Self::raw) and [`crate::ports`].\npub fn f() {}\n",
    );
    assert!(
        rust_findings(&d).is_empty(),
        "a Rust path is not a repository path: {:?}",
        rust_findings(&d)
    );
}

/// A path written inside a crate and starting at that crate's own directory
/// means what its author meant. Reporting it would be reporting the reader's
/// convention back at them.
#[test]
fn test_a_crate_relative_path_resolves() {
    let d = rust_fixture(
        "crates/2-sema/axle_sema/src/lower.rs",
        "//! Driven by `tests/harness.rs`.\npub fn f() {}\n",
    );
    write(
        d.path(),
        "crates/2-sema/axle_sema/tests/harness.rs",
        "// the harness\n",
    );
    assert!(
        rust_findings(&d).is_empty(),
        "the crate's own tree is tried after the repository root: {:?}",
        rust_findings(&d)
    );
}

/// Non-vacuity: the Rust pass must actually read something. A clean report
/// over a corpus it never opened is the failure every check here guards.
#[test]
fn test_the_rust_pass_examines_references() {
    let d = rust_fixture(
        "crates/2-sema/axle_sema/src/lower.rs",
        "//! Held by `check_real_gate.sh`, over `crates/2-sema/axle_sema/src/lower.rs`.\npub fn f() {}\n",
    );
    let mut cfg = Config::for_repo(d.path().to_path_buf());
    cfg.roots = vec!["docs/internal".to_string()];
    let report = run(&cfg);
    assert!(
        report.references_checked >= 2,
        "the two claims in that comment must both be examined, not skipped: {} examined",
        report.references_checked
    );
    assert!(report.findings.is_empty(), "and both of them resolve");
}

// ── a root that names one file ──────────────────────────────────────

/// A root that scans, told from a root that is silently skipped — walking a
/// file as a directory yields nothing and reads as a page with no finding.
///
/// Both halves go red without the fix: `is_clean` requires `proved_something`,
/// so the accept half catches the same skip from the other side.
#[test]
fn test_a_file_root_rejects_a_broken_reference_in_a_top_level_page() {
    let f = Fixture::with_page("# Docs\n");
    write(
        f.dir.path(),
        "CLAUDE.md",
        "See [the gone page](nowhere.md).\n",
    );
    let mut cfg = Config::for_repo(f.dir.path().to_path_buf());
    cfg.roots = vec!["CLAUDE.md".to_string()];
    let report = run(&cfg);
    assert!(
        report.findings.iter().any(|x| x.rule == Rule::DeadLink),
        "a root naming one file must be read, not walked as a directory"
    );
}

#[test]
fn test_a_file_root_accepts_a_reference_that_resolves() {
    let f = Fixture::with_page("# Docs\n");
    write(
        f.dir.path(),
        "CLAUDE.md",
        "See [the other page](docs/internal/other.md).\n",
    );
    let mut cfg = Config::for_repo(f.dir.path().to_path_buf());
    cfg.roots = vec!["CLAUDE.md".to_string()];
    let report = run(&cfg);
    assert!(
        report.is_clean(),
        "the target exists in the fixture:\n{}",
        report.render()
    );
}

// ── unknown-module-path ─────────────────────────────────────────────

#[test]
fn test_unknown_module_path_rejects_an_item_the_module_does_not_define() {
    let f = Fixture::with_page("Read by `hir_builder::annotation::gone`.\n");
    assert!(
        f.rejects(Rule::UnknownModulePath),
        "a name the module does not define must be reported"
    );
}

#[test]
fn test_unknown_module_path_rejects_a_module_missing_from_a_crate_path() {
    let f = Fixture::with_page("See `axle_sema_lowering::hir_builder::nope::lower`.\n");
    assert!(
        f.rejects(Rule::UnknownModulePath),
        "a module the crate does not hold must be reported"
    );
}

/// A build script's module is named by its directory, and held to what it
/// defines like any other.
#[test]
fn test_unknown_module_path_rejects_a_name_a_build_script_module_lacks() {
    let f = Fixture::with_page("See `axle_sema::build_modules::metadata::gone`.\n");
    assert!(
        f.rejects(Rule::UnknownModulePath),
        "a name the build-script module does not define must be reported"
    );
}

#[test]
fn test_unknown_module_path_accepts_items_methods_and_crate_paths() {
    let f = Fixture::with_page(
        "`hir_builder::annotation::read`, `annotation::word`, `annotation::Resolved`, \
         `axle_sema_lowering::hir_builder::lower`, `axle_sema::moved::relocated`, \
         `axle_sema::build_modules::metadata::carry`.\n",
    );
    assert!(
        !f.rejects(Rule::UnknownModulePath),
        "items, impl methods, crate-rooted and `#[path]` modules exist: {:?}",
        f.findings()
    );
}

#[test]
fn test_unknown_module_path_accepts_a_family_by_its_prefix() {
    let f = Fixture::with_page("The labels `annotation::LL_VEC_` name.\n");
    assert!(!f.rejects(Rule::UnknownModulePath), "{:?}", f.findings());
    let g = Fixture::with_page("The labels `annotation::LL_NONE_` name.\n");
    assert!(g.rejects(Rule::UnknownModulePath));
}

/// A module that expands an item macro may define anything: silence, not a
/// guess.
#[test]
fn test_unknown_module_path_accepts_any_name_in_an_opaque_module() {
    let f = Fixture::with_page("From `generated::whatever_the_macro_made`.\n");
    assert!(!f.rejects(Rule::UnknownModulePath), "{:?}", f.findings());
}

/// Heads that belong to another namespace are no claim about this tree.
#[test]
fn test_unknown_module_path_leaves_foreign_heads_alone() {
    let f = Fixture::with_page(
        "`mem::take`, `std::mem::take`, `crate::config::WIDTH`, `self::x::y`, \
         `nowhere::at_all`.\n",
    );
    assert!(!f.rejects(Rule::UnknownModulePath), "{:?}", f.findings());
}
