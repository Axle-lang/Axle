//! `axle_codegen` names LLVM nowhere.
//!
//! The back end reaches LLVM through `axle_codegen_llvm_kernel` and through nothing
//! else: `inkwell` is absent from its manifest, so a file naming it does not
//! compile. What this rule holds is the step before that — the import somebody
//! adds back, together with the manifest line that would make it build.
//!
//! # The counter that says the opposite of the truth
//!
//! The obvious metric — how many distinct inkwell types are named — moves the
//! wrong way while a back end is being weaned off one. Hoisting
//! `inkwell::values::PointerValue<'ctx>` out of a signature into a `use` at the
//! top is exactly what the work asks for, and it makes the name *countable*
//! where it was buried in a path. A branch that did that across the back end
//! cut total mentions by a fifth while the distinct-name count went **up** by
//! four. So the unit is every mention, per folder — and the ceiling every
//! folder now holds is zero.
//!
//! # What is counted
//!
//! Occurrences of the identifier in the **syntax tree** — a `use` tree's
//! segments, a path in a signature or an expression — in production items
//! only. Not comments: prose naming inkwell to explain why a wrapper exists
//! costs nothing and taxing it would push writers to explain less.

use std::path::{Path, PathBuf};

use syn::visit::{self, Visit};
use syn::{Item, UseTree};

use super::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

/// The crate this rule is about. The kernel names LLVM because it is the one
/// place that should.
const CRATE: &str = "axle_codegen";

/// The identifier being counted.
const NAME: &str = "inkwell";

/// The folders allowed to name it, and how many times.
///
/// Empty, and that is the whole statement: the back end holds no LLVM type, so
/// every folder's ceiling is zero and a folder absent from this table holds
/// none. An entry here would be a reduction somebody paid for, given back.
const CEILINGS: &[(&str, usize)] = &[];

pub struct InkwellDoesNotGrow;

impl Pass for InkwellDoesNotGrow {
    fn rule(&self) -> Rule {
        Rule::InkwellDoesNotGrow
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        let mut per_folder: Vec<(String, usize, PathBuf, usize)> = Vec::new();
        for file in corpus.production() {
            if file.crate_name() != Some(CRATE) {
                continue;
            }
            let Some(folder) = folder_of(&file.path) else {
                continue;
            };
            let mut walk = Walk { count: 0, line: 0 };
            walk.visit_file(&file.ast);
            if walk.count == 0 {
                continue;
            }
            match per_folder.iter_mut().find(|(f, ..)| *f == folder) {
                Some(entry) => entry.1 += walk.count,
                None => per_folder.push((folder, walk.count, file.path.clone(), walk.line)),
            }
        }

        for (folder, held, path, line) in per_folder {
            let ceiling = CEILINGS
                .iter()
                .find(|(f, _)| *f == folder)
                .map_or(0, |(_, c)| *c);
            if held <= ceiling {
                continue;
            }
            report.push(Finding {
                rule: Rule::InkwellDoesNotGrow,
                file: path,
                line,
                found: format!("`{folder}` names {NAME} {held} times, ceiling {ceiling}"),
                remedy: "ask the kernel for what this needs, or add the door it is \
                         missing there. The ceiling only ever comes down: raising \
                         it spends the reduction somebody else paid for"
                    .to_string(),
            });
        }
    }
}

/// The folder a source belongs to: the path under `src/`, one level deep, with
/// a file at the crate root keyed on its own name.
fn folder_of(path: &Path) -> Option<String> {
    let rel = path.to_string_lossy().replace('\\', "/");
    let after = rel.split("/src/").nth(1)?;
    let parts: Vec<&str> = after.split('/').collect();
    Some(match parts.len() {
        1 | 2 => parts[0].to_string(),
        _ => format!("{}/{}", parts[0], parts[1]),
    })
}

struct Walk {
    count: usize,
    /// The first mention's line, so a finding points somewhere real.
    line: usize,
}

impl Walk {
    fn hit(&mut self, span: proc_macro2::Span) {
        if self.count == 0 {
            self.line = line_of(span);
        }
        self.count += 1;
    }
}

/// Every segment a `use` tree names, so a grouped or renamed import counts the
/// same as a plain one.
fn use_tree_segments(tree: &syn::UseTree, out: &mut Vec<proc_macro2::Span>) {
    match tree {
        UseTree::Path(p) => {
            if p.ident == NAME {
                out.push(p.ident.span());
            }
            use_tree_segments(&p.tree, out);
        }
        UseTree::Name(n) => {
            if n.ident == NAME {
                out.push(n.ident.span());
            }
        }
        UseTree::Rename(r) => {
            if r.ident == NAME {
                out.push(r.ident.span());
            }
        }
        UseTree::Group(g) => {
            for t in &g.items {
                use_tree_segments(t, out);
            }
        }
        UseTree::Glob(_) => {}
    }
}

impl<'ast> Visit<'ast> for Walk {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if item_is_test_gated(item) {
            return;
        }
        if let Item::Use(u) = item {
            let mut spans = Vec::new();
            use_tree_segments(&u.tree, &mut spans);
            for s in spans {
                self.hit(s);
            }
        }
        visit::visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if impl_item_is_test_gated(item) {
            return;
        }
        visit::visit_impl_item(self, item);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        for seg in &path.segments {
            if seg.ident == NAME {
                self.hit(seg.ident.span());
            }
        }
        visit::visit_path(self, path);
    }
}
