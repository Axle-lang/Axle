//! The `axle` blocks of the user-facing docs, held to the language.
//!
//! `axle_doccheck` resolves links, anchors and cited paths; it never compiles a
//! block, so an example that stops compiling keeps claiming it compiles. This
//! gate walks `docs/public`, takes every fenced `axle` block and reads it through
//! the same sema path as a sample:
//!
//! - a block containing `fn main` is a complete program and must pass;
//! - a block whose first non-empty line is `// doc-check: skip — <reason>` is
//!   context rather than a program (one file of a multi-file project);
//! - a block carrying a `✗ E0NNN` marker documents a rejection and must fail
//!   with that code;
//! - a block carrying both `✓` and `✗` shows an accepted line beside a refused
//!   one and is read as prose.
//!
//! A fragment — no `fn main`, no marker — is an excerpt and is not compiled.
//! Discovery is the tree itself, so a new page needs no registration here.

use std::fs;
use std::path::{Path, PathBuf};

use axle_cli::pipeline::{analyze_capturing, AnalysisOutcome};

use crate::support::{outcome_matches_expected, outcome_summary, workspace_root};

/// A fenced `axle` block and the line its opening fence sits on.
struct Block {
    /// 1-based line of the opening fence, for the failure message.
    line: usize,
    body: String,
}

#[test]
fn doc_blocks_compile_or_fail_as_marked() {
    let root = workspace_root().join("docs/public");
    let mut docs = Vec::new();
    collect_markdown(&root, &mut docs);
    assert!(!docs.is_empty(), "no markdown under {}", root.display());

    let mut compiled = 0usize;
    let mut refusals = 0usize;
    let mut skipped = 0usize;
    let mut failures: Vec<String> = Vec::new();

    for path in &docs {
        let text =
            fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        for (line, fence) in unreadable_fences(&text) {
            failures.push(format!(
                "{}:{line}: fence `{fence}` — this gate reads a bare ```axle; a block it must \
                 not compile says so on its first line",
                path.display()
            ));
        }
        for block in blocks(&text) {
            let Some(first) = block.body.lines().find(|line| !line.trim().is_empty()) else {
                continue;
            };
            if first.trim_start().starts_with("// doc-check: skip") {
                skipped += 1;
                continue;
            }
            // A block showing an accepted line beside a refused one is a
            // side-by-side illustration: it is neither a program to compile nor
            // a rejection to reproduce.
            if block.body.contains('✓') && block.body.contains('✗') {
                skipped += 1;
                continue;
            }
            let marked = expected_refusal(&block.body);
            if marked.is_none() && !block.body.contains("fn main") {
                continue;
            }
            let at = format!("{}:{}", path.display(), block.line);
            let outcome = analyze_capturing(&block.body, &at);
            match marked {
                Some(code) => {
                    refusals += 1;
                    if !documents_refusal(&outcome, &code) {
                        failures.push(format!(
                            "{at}: documents a {code} refusal, got {}",
                            outcome_summary(&outcome)
                        ));
                    }
                }
                None => {
                    compiled += 1;
                    if !matches!(outcome, AnalysisOutcome::Passed) {
                        failures.push(format!(
                            "{at}: must compile, got {}",
                            outcome_summary(&outcome)
                        ));
                    }
                }
            }
        }
    }

    assert!(
        failures.is_empty(),
        "doc blocks that disagree with the compiler:\n{}",
        failures.join("\n")
    );
    assert!(
        compiled > 0 || refusals > 0,
        "no doc block was compiled — this gate would pass vacuously"
    );
    eprintln!("doc blocks: {compiled} compiled, {refusals} expected refusals, {skipped} skipped");
}

/// The E-code a block documents as refused (`✗ E0504`), if it names one.
/// `ANY` when it marks a refusal without naming the code.
fn expected_refusal(body: &str) -> Option<String> {
    let after = body.split_once('✗')?.1.trim_start();
    let code: String = after
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    if code.len() == 5 && code.starts_with('E') && code[1..].chars().all(|c| c.is_ascii_digit()) {
        Some(code)
    } else {
        Some("ANY".into())
    }
}

/// Whether the doc's claim about a refusal holds: the block fails, with the
/// named code when it names one.
fn documents_refusal(outcome: &AnalysisOutcome, code: &str) -> bool {
    match code {
        "ANY" => !matches!(outcome, AnalysisOutcome::Passed),
        code => outcome_matches_expected(outcome, code),
    }
}

/// The fences this gate does not read: an `axle` fence carrying anything but
/// the bare language name. Reported rather than skipped — a block the gate
/// silently ignores is a block whose rot it silently blesses.
fn unreadable_fences(text: &str) -> Vec<(usize, String)> {
    text.lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let fence = line.trim();
            (fence.starts_with("```axle") && fence != "```axle")
                .then(|| (index + 1, fence.to_string()))
        })
        .collect()
}

fn blocks(text: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut open: Option<(usize, String)> = None;
    for (index, line) in text.lines().enumerate() {
        match open.take() {
            None => {
                if line.trim_end() == "```axle" {
                    open = Some((index + 1, String::new()));
                }
            }
            Some((line_no, mut body)) => {
                if line.trim_start().starts_with("```") {
                    out.push(Block {
                        line: line_no,
                        body,
                    });
                } else {
                    body.push_str(line);
                    body.push('\n');
                    open = Some((line_no, body));
                }
            }
        }
    }
    out
}

fn collect_markdown(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_markdown(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "md") {
            out.push(path);
        }
    }
}
