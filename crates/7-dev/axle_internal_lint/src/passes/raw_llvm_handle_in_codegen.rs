//! The raw LLVM handle behind an inkwell value is the kernel's.
//!
//! `AsValueRef` / `AsTypeRef` hand out the pointer LLVM interns a value or a
//! type at, and `llvm_sys` is the C API reached through it. Both are how a
//! back-end site does something inkwell does not expose — and both are how it
//! ends up owning an `unsafe` block, a safety argument, and a bounds guard
//! that the kernel already wrote.
//!
//! It had happened three ways at once. `LLVMSetNUW` was patched onto a loop
//! induction beside `builder/operators/flags.rs`, whose module doc says in as many words
//! that the rest of the back end never writes it again — and the kernel's copy
//! also handles the constant-folded case the hand-rolled one did not.
//! `LLVMReplaceMDNodeOperandWith` was re-derived beside
//! `MdNode::distinct_self_referential`, minus the reserved identity slot that
//! makes the shape's one mistake unwritable. And ten cache keys took
//! `as_value_ref() as u64` inline, two of them in the very file holding the
//! helper that answers it — a `u64` the keys then held three of, side by side,
//! where a transposition compiles.
//!
//! So the rule is the handle itself, not the `unsafe` around it: taking the
//! pointer is safe and is where every one of those started.

use syn::visit::{self, Visit};
use syn::{Item, UseTree};

use super::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

/// The crate this rule is about. The kernel names these because it is the one
/// holding the audited `unsafe`.
const CRATE: &str = "axle_codegen";

/// The handle traits and the C API reached through them.
const RAW: [&str; 3] = ["AsValueRef", "AsTypeRef", "llvm_sys"];

pub struct RawLlvmHandleInCodegen;

impl Pass for RawLlvmHandleInCodegen {
    fn rule(&self) -> Rule {
        Rule::RawLlvmHandleInCodegen
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            if file.crate_name() != Some(CRATE) {
                continue;
            }
            let mut walk = Walk { out: Vec::new() };
            walk.visit_file(&file.ast);
            for (line, found) in walk.out {
                report.push(Finding {
                    rule: Rule::RawLlvmHandleInCodegen,
                    file: file.path.clone(),
                    line,
                    found,
                    remedy: "ask the kernel instead — `.ssa_id()` / `.llvm_type_id()` \
                             for an identity, `int_arith_flags` for a no-wrap flag, \
                             `MdNode::distinct_self_referential` for a distinct node. \
                             A shape none of them holds is a door to add there, where \
                             the `unsafe` is audited"
                        .to_string(),
                });
            }
        }
    }
}

struct Walk {
    out: Vec<(usize, String)>,
}

/// Every name a `use` tree brings in, so a grouped or renamed import is read
/// the same as a plain one.
fn use_tree_names(tree: &syn::UseTree, out: &mut Vec<(String, proc_macro2::Span)>) {
    match tree {
        UseTree::Path(p) => {
            out.push((p.ident.to_string(), p.ident.span()));
            use_tree_names(&p.tree, out);
        }
        UseTree::Name(n) => out.push((n.ident.to_string(), n.ident.span())),
        UseTree::Rename(r) => out.push((r.ident.to_string(), r.ident.span())),
        UseTree::Group(g) => {
            for t in &g.items {
                use_tree_names(t, out);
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
            let mut names = Vec::new();
            use_tree_names(&u.tree, &mut names);
            for (name, span) in names {
                if RAW.contains(&name.as_str()) {
                    self.out.push((line_of(span), format!("use … {name}")));
                }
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

    /// The qualified spelling, which no import would have reported.
    fn visit_path(&mut self, path: &'ast syn::Path) {
        if path.segments.len() > 1 {
            if let Some(seg) = path
                .segments
                .iter()
                .find(|s| RAW.contains(&s.ident.to_string().as_str()))
            {
                self.out
                    .push((line_of(seg.ident.span()), format!("{}::…", seg.ident)));
            }
        }
        visit::visit_path(self, path);
    }
}
