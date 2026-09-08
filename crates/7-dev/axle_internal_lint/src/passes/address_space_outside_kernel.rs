//! The address space a pointer lives in is the kernel's to choose.
//!
//! `ptr_type(AddressSpace::default())` is the LLVM spelling of "a pointer",
//! and it had been written twenty-nine times across `axle_codegen` beside
//! three doors that already answered it — one of which carried a doc comment
//! saying it mirrored another so both sides would spell it the same way. A
//! mirror with a note is not a source.
//!
//! The cost is not the repetition. It is that the address space is a *target*
//! fact: on a device target the default is not zero, and a lowering that names
//! it locally is a site nothing would send anyone back to. `opaque_ptr_type`
//! is where it is decided, so a codegen file has no reason to name the type at
//! all.
//!
//! Test code is not read, and deliberately: a fixture that spells the address
//! space itself and compares against what production emits is a *check* on the
//! door rather than a copy of it — it is what would go red if the door started
//! answering something else.

use syn::visit::Visit;

use super::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

/// The crate this rule is about. The kernel names `AddressSpace` because it is
/// the one deciding.
const CRATE: &str = "axle_codegen";

/// The inkwell type that names an address space.
const NAME: &str = "AddressSpace";

pub struct AddressSpaceOutsideKernel;

impl Pass for AddressSpaceOutsideKernel {
    fn rule(&self) -> Rule {
        Rule::AddressSpaceOutsideKernel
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
                    rule: Rule::AddressSpaceOutsideKernel,
                    file: file.path.clone(),
                    line,
                    found,
                    remedy: "ask for the pointer type instead of building it — \
                             `cg.opaque_ptr_type()` from a carrier, or the kernel's \
                             `opaque_ptr_type(ctx)` from a bare `&Context`"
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
        syn::UseTree::Path(p) => use_tree_names(&p.tree, out),
        syn::UseTree::Name(n) => out.push((n.ident.to_string(), n.ident.span())),
        syn::UseTree::Rename(r) => out.push((r.ident.to_string(), r.ident.span())),
        syn::UseTree::Group(g) => {
            for t in &g.items {
                use_tree_names(t, out);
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
            let mut names = Vec::new();
            use_tree_names(&u.tree, &mut names);
            for (name, span) in names {
                if name == NAME {
                    self.out.push((line_of(span), format!("use … {NAME}")));
                }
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

    /// The qualified spelling, which no import would have reported.
    fn visit_path(&mut self, path: &'ast syn::Path) {
        if let Some(seg) = path.segments.iter().find(|s| s.ident == NAME) {
            if path.segments.len() > 1 {
                self.out
                    .push((line_of(seg.ident.span()), format!("{NAME}::…")));
            }
        }
        syn::visit::visit_path(self, path);
    }
}
