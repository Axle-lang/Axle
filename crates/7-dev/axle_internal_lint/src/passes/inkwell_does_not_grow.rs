//! `axle_codegen` names LLVM in fewer places than it did, never more.
//!
//! The target is that `inkwell` leaves `axle_codegen`'s manifest entirely and
//! only `axle_codegen_kernel` names LLVM. Between here and there the useful
//! guarantee is monotone: a folder may fall, and may not rise.
//!
//! # The counter that says the opposite of the truth
//!
//! The obvious metric — how many distinct inkwell types are named — moves the
//! wrong way. Hoisting `inkwell::values::PointerValue<'ctx>` out of a
//! signature into a `use` at the top is exactly what the repository asks for,
//! and it makes the name *countable* where it was buried in a path. A branch
//! that did that across the back end cut total mentions by a fifth while the
//! distinct-name count went **up** by four. A ratchet on distinct names would
//! punish the right move and reward the wrong one.
//!
//! So the unit is every mention, per folder. Per folder because one number for
//! the crate lets an increase here hide behind a decrease there, and because a
//! folder is the grain a single change touches.
//!
//! # What is counted
//!
//! Occurrences of the identifier in the **syntax tree** — a `use` tree's
//! segments, a path in a signature or an expression — in production items
//! only. Not comments: prose naming inkwell to explain why something is the
//! way it is costs nothing and taxing it would push writers to explain less.
//!
//! # Lowering a ceiling
//!
//! When a folder falls, its row falls with it, in the same commit. A ceiling
//! left above what the tree holds is slack the next change spends without
//! anyone deciding to.

use syn::visit::Visit;

use super::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

/// The crate this rule is about. The kernel names LLVM because it is the one
/// place that should.
const CRATE: &str = "axle_codegen";

/// The identifier being counted.
const NAME: &str = "inkwell";

/// What each folder holds today, and may not exceed.
///
/// Keyed on the path under `src/`, with a file at the crate root keyed on its
/// own name. A folder absent from this table holds none and may hold none —
/// which is the point: a new folder starts at zero rather than at whatever it
/// happened to be written with.
const CEILINGS: &[(&str, usize)] = &[
    ("hir_codegen/optimization", 44),
    ("hir_codegen/expr", 42),
    ("hir_codegen/ctx", 32),
    ("hir_codegen/concurrency", 25),
    ("hir_codegen", 22),
    ("hir_codegen/mem", 22),
    ("hir_codegen/alloc", 21),
    ("hir_codegen/ops", 21),
    ("hir_codegen/aggregates", 19),
    ("hir_codegen/builtins", 18),
    ("hir_codegen/vector_builtins", 16),
    ("lib.rs", 13),
    ("hir_codegen/exceptions", 12),
    ("binary/object", 10),
    ("hir_codegen/loops", 10),
    ("hir_codegen/assignment", 7),
    ("compiler", 6),
    ("config.rs", 5),
    ("hir_codegen/functions", 5),
    ("hir_codegen/runtime", 5),
    ("hir_codegen/stmt", 4),
    ("post_link.rs", 3),
    ("error", 2),
    ("error/msg", 2),
    ("hir_codegen/closures", 2),
    ("attribution.rs", 1),
    ("bitcode_link.rs", 1),
];

pub struct InkwellDoesNotGrow;

impl Pass for InkwellDoesNotGrow {
    fn rule(&self) -> Rule {
        Rule::InkwellDoesNotGrow
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        let mut per_folder: Vec<(String, usize, std::path::PathBuf, usize)> = Vec::new();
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
fn folder_of(path: &std::path::Path) -> Option<String> {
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
        syn::UseTree::Path(p) => {
            if p.ident == NAME {
                out.push(p.ident.span());
            }
            use_tree_segments(&p.tree, out);
        }
        syn::UseTree::Name(n) => {
            if n.ident == NAME {
                out.push(n.ident.span());
            }
        }
        syn::UseTree::Rename(r) => {
            if r.ident == NAME {
                out.push(r.ident.span());
            }
        }
        syn::UseTree::Group(g) => {
            for t in &g.items {
                use_tree_segments(t, out);
            }
        }
        syn::UseTree::Glob(_) => {}
    }
}

impl<'ast> Visit<'ast> for Walk {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if item_is_test_gated(item) {
            return;
        }
        if let syn::Item::Use(u) = item {
            let mut spans = Vec::new();
            use_tree_segments(&u.tree, &mut spans);
            for s in spans {
                self.hit(s);
            }
        }
        syn::visit::visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if impl_item_is_test_gated(item) {
            return;
        }
        syn::visit::visit_impl_item(self, item);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        for seg in &path.segments {
            if seg.ident == NAME {
                self.hit(seg.ident.span());
            }
        }
        syn::visit::visit_path(self, path);
    }
}
