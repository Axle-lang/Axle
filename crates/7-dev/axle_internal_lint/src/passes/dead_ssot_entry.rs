//! A `pub` entry of a codegen SSOT table that no call site reads.
//!
//! CONV-005…009 make two tables mandatory: an LLVM label is written in the
//! back end's label table, a diagnostic message in its message table. Both are
//! `pub` items in `pub` modules, so `dead_code` never looks at them: when the
//! last site that read an entry is deleted, the entry stays, and the next
//! reader of the table believes it describes a live emission path.
//!
//! The state is not hypothetical: a label can name a block no lowering emits,
//! a message can hold text no program prints, and nothing about either tells
//! the next reader of the table that it is not live.
//!
//! # What counts as read
//!
//! The name appearing as an identifier anywhere in the corpus **outside the
//! table's own file or directory**. A self-test beside the entry does not
//! count: a factory whose only caller is its own neighbour is a factory
//! nothing emits, which is exactly the state this rule is for. Both table
//! roots are excluded whole, so a message quoting a sibling, or a label a
//! sibling pairs with, does not keep that sibling alive either.
//!
//! Reading the name rather than the call is deliberate. A table entry is
//! referenced through a `use`, a qualified path, a bare import and a macro
//! body alike, and every one of them is the same fact: something names it.
//!
//! # Which entries are the table's
//!
//! The declarations come out of the syntax tree, so a `#[cfg(test)]` label is
//! not a table entry at all, and a `pub fn` indented inside an inline test
//! module is not collected as one. A text scan of the formatted shape would
//! have to guess both.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use syn::visit::{self, Visit};
use syn::{Item, Visibility};

use super::{item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

/// A `pub` entry of a codegen SSOT table that no call site reads.
pub struct DeadSsotEntry;

/// One `pub` name a table declares, with where it is declared.
struct TableEntry {
    name: String,
    file: PathBuf,
    line: usize,
}

/// The label table — one directory, re-exported flat by its `mod.rs`.
const LABELS: &str = "crates/3-codegen/axle_codegen_lowering/src/labels/";

/// The message table — one directory, re-exported flat by its `mod.rs`.
const MESSAGES: &str = "crates/3-codegen/axle_codegen_lowering/src/error/msg/";

/// Whether a repository-relative path is one of the two tables, on either
/// side of the question: a declaration to collect, or a root a reader's scan
/// must skip.
fn in_a_table(path: &str) -> bool {
    path.starts_with(LABELS) || path.starts_with(MESSAGES)
}

impl Pass for DeadSsotEntry {
    fn rule(&self) -> Rule {
        Rule::DeadSsotEntry
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        let entries = table_entries(corpus);
        if entries.is_empty() {
            return;
        }
        let declared: BTreeSet<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        let read = read_names(corpus, &declared);
        for entry in &entries {
            if read.contains(entry.name.as_str()) {
                continue;
            }
            report.push(Finding {
                rule: Rule::DeadSsotEntry,
                file: entry.file.clone(),
                line: entry.line,
                found: entry.name.clone(),
                remedy: "delete the entry — nothing outside the table names it, so no \
                         lowering emits it, and `dead_code` never reported it because the \
                         table is `pub`"
                    .to_string(),
            });
        }
    }
}

/// Every `pub` name the two tables declare, from the syntax tree.
fn table_entries(corpus: &Corpus) -> Vec<TableEntry> {
    let mut out = Vec::new();
    for file in &corpus.files {
        if !in_a_table(&relative(&file.path)) {
            continue;
        }
        let mut walk = Decls {
            file: &file.path,
            out: &mut out,
        };
        visit::visit_file(&mut walk, &file.ast);
    }
    out
}

struct Decls<'a> {
    file: &'a PathBuf,
    out: &'a mut Vec<TableEntry>,
}

impl<'ast, 'a> Visit<'ast> for Decls<'a> {
    fn visit_item(&mut self, item: &'ast Item) {
        if item_is_test_gated(item) {
            return;
        }
        let (vis, ident) = match item {
            Item::Fn(f) => (&f.vis, &f.sig.ident),
            Item::Const(c) => (&c.vis, &c.ident),
            Item::Static(s) => (&s.vis, &s.ident),
            _ => {
                visit::visit_item(self, item);
                return;
            }
        };
        if is_visible(vis) {
            self.out.push(TableEntry {
                name: ident.to_string(),
                file: self.file.clone(),
                line: line_of(ident.span()),
            });
        }
        visit::visit_item(self, item);
    }
}

/// A `pub`, `pub(crate)` or `pub(super)` entry is the table's surface; an item
/// with no visibility modifier is a private helper and not what the rule is
/// about.
fn is_visible(vis: &Visibility) -> bool {
    !matches!(vis, Visibility::Inherited)
}

/// The declared names named somewhere outside the two tables.
fn read_names(corpus: &Corpus, declared: &BTreeSet<&str>) -> BTreeSet<String> {
    let mut read = BTreeSet::new();
    for file in &corpus.files {
        if in_a_table(&relative(&file.path)) {
            continue;
        }
        for word in words(&file.text) {
            if declared.contains(word) {
                read.insert(word.to_string());
            }
        }
    }
    read
}

/// Every identifier-shaped word of a source: a maximal run of alphanumerics
/// and `_`. Splitting on anything else is what makes a mention inside a macro
/// body, a doc comment or a string count exactly as `grep -w` does, and what
/// keeps `LL_ARR_FILL` from matching inside `LL_ARR_FILL_COUNT`.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
}

/// A repository-relative path with forward slashes, so the two tables match on
/// every host.
fn relative(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}
