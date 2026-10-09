//! The runtime names no OS-facing module of `std`.
//!
//! Each of `std::{env, fs, io, net, process, thread, time}` is an entry point
//! whose body reaches `panic!`, which is what puts the panic machinery — the
//! formatter, the backtrace, the unwinder's tables — on the link line of every
//! program this compiler produces. One edge pays for the whole floor, and no
//! test goes red.
//!
//! # No allowlist, deliberately
//!
//! Every forbidden module already has its seam inside the runtime:
//! `ffi/os_time.rs` (clocks, sleep), `ffi/fs_shims/` (filesystem),
//! `ffi/process_args/` (the command line), `concurrency/thread/os_thread.rs` (threads),
//! `concurrency/sync/platform/` (parking), `diag.rs` / `halt.rs` (stderr and the
//! two early stops). A new need is one of those seams to extend, not an
//! exception to grant here — an allowlist would be the door the floor comes
//! back through.
//!
//! The environment is **two** seams, and picking the wrong one voids a proof.
//! `ffi/os_env.rs` answers the runtime's own tuning knobs, read before a second
//! thread exists and never again; `ffi/process_env/` answers the *language's*
//! environment, sound because a write is refused once a thread exists.
//!
//! # Why the tree and not the line
//!
//! `use std::{fs, ptr};` is an edge and `use std::{ptr, mem};` is not, so the
//! names inside the braces decide — and past the line width rustfmt writes that
//! group across several lines, leaving `use std::{` alone with each name below
//! it carrying no `std::` at all. A `use` tree has the names already, at any
//! formatting, and a `std::fs` written in a comment explaining a seam is not in
//! it.
//!
//! The rule is on `axle_runtime` alone. `axle_stdlib` embeds its dependencies
//! and is the archive the linker loads first, so the floor is its too — but its
//! dependencies still name `std`, and a gate red on arrival is a gate somebody
//! switches off. The seams those dependencies would need are wider than this
//! rule's subject and are not enumerated, so the rule stops at the crate where
//! it is green.

use syn::visit::{self, Visit};
use syn::UseTree;

use super::{item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

pub struct NoStdInRuntimeLeaf;

/// The crate whose leaf must stay free of the floor.
const CRATE: &str = "axle_runtime";

/// The OS-facing modules of `std`.
const FORBIDDEN: &[&str] = &["env", "fs", "io", "net", "process", "thread", "time"];

impl Pass for NoStdInRuntimeLeaf {
    fn rule(&self) -> Rule {
        Rule::StdInRuntimeLeaf
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            if file.crate_name() != Some(CRATE) {
                continue;
            }
            let mut w = StdEdges { out: Vec::new() };
            w.visit_file(&file.ast);
            for (line, found) in w.out {
                report.push(Finding {
                    rule: Rule::StdInRuntimeLeaf,
                    file: file.path.clone(),
                    line,
                    found,
                    remedy: "extend the seam that already answers this — `ffi/os_time.rs`, \
                             `ffi/fs_shims/`, `ffi/process_args/`, `concurrency/thread/os_thread.rs`, \
                             `concurrency/sync/platform/`, `diag.rs` / `halt.rs`. Each of these \
                             `std` modules reaches `panic!`, which puts the panic machinery on \
                             the link line of every program this compiler produces"
                        .to_string(),
                });
            }
        }
    }
}

struct StdEdges {
    out: Vec<(usize, String)>,
}

impl StdEdges {
    /// Walk a `use` tree rooted at `std`, noting every forbidden module it
    /// brings in — at any nesting, so a group inside a group is read too.
    fn note_use(&mut self, tree: &UseTree, line: usize) {
        match tree {
            UseTree::Path(p) => {
                if FORBIDDEN.contains(&p.ident.to_string().as_str()) {
                    self.out.push((line, format!("std::{}", p.ident)));
                }
            }
            UseTree::Name(n) => {
                if FORBIDDEN.contains(&n.ident.to_string().as_str()) {
                    self.out.push((line, format!("std::{}", n.ident)));
                }
            }
            UseTree::Rename(r) => {
                if FORBIDDEN.contains(&r.ident.to_string().as_str()) {
                    self.out.push((line, format!("std::{}", r.ident)));
                }
            }
            UseTree::Group(g) => {
                for item in &g.items {
                    self.note_use(item, line);
                }
            }
            // `use std::*;` brings every one of them in at once.
            UseTree::Glob(_) => self.out.push((line, "std::*".to_string())),
        }
    }
}

impl<'ast> Visit<'ast> for StdEdges {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if item_is_test_gated(item) {
            return;
        }
        if let syn::Item::Use(u) = item {
            if let UseTree::Path(root) = &u.tree {
                if root.ident == "std" {
                    self.note_use(&root.tree, line_of(root.ident.span()));
                }
            }
        }
        visit::visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if super::impl_item_is_test_gated(item) {
            return;
        }
        visit::visit_impl_item(self, item);
    }

    /// The qualified spelling, `std::fs::read(…)`, which needs no import.
    fn visit_path(&mut self, path: &'ast syn::Path) {
        let segs: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        if let [first, second, ..] = segs.as_slice() {
            if first == "std" && FORBIDDEN.contains(&second.as_str()) {
                let line = path.segments.first().map_or(0, |s| line_of(s.ident.span()));
                self.out.push((line, format!("std::{second}")));
            }
        }
        visit::visit_path(self, path);
    }
}
