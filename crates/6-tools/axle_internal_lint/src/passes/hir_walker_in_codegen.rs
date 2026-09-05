//! CONV-001 — no codegen function derives a fact from an HIR node's shape.
//!
//! The sibling rule catches a `HirVisit` implementation. This closes the side
//! door: a hand-rolled predicate taking an HIR reference and returning a fact —
//! `fn(&HirExpr) -> bool`, `fn(&HirBlock) -> Option<_>`, `fn(&HirLocal) -> u64`.
//! Such a signature *is* "codegen decided X from HIR shape"; the decision
//! belongs in a sema pass that stamps a field, with codegen reading the field.
//!
//! A `Result<_, CodegenError>` return is deliberately not a fact: that is a
//! lowering, and it emits IR rather than answering a question.
//!
//! # What the tree sees that the text did not
//!
//! This is the rule whose text form needed the most machinery, and it is worth
//! naming what that machinery was for. rustfmt breaks a signature past the
//! width, so the gate could not read source lines at all: it grew a helper
//! that re-joined every signature before matching, because real predicates had
//! been living in the hole where a parameter list wrapped. The pattern that
//! then ran over the joined text is four hundred characters, and it has to
//! spell out — as alternatives — a leading visibility modifier, an optional
//! lifetime on the reference, and an optional module path in front of the type.
//! Each of those is a spelling of the same declaration, and each was a hole
//! until somebody thought of it.
//!
//! Here it is one question of the parsed signature: does a parameter's type
//! reference an HIR node, and is the return type one of the fact shapes. The
//! joining helper, the visibility alternation, the lifetime alternation and the
//! path alternation all have nothing left to do.

use super::{item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

const CRATE: &str = "axle_codegen";

/// The HIR nodes whose *shape* is sema's to read. `HirType` is deliberately
/// absent: a type is data codegen must read to choose its LLVM types, and that
/// is the line CONV-001 draws.
const NODES: [&str; 7] = [
    "HirExpr",
    "HirBlock",
    "HirStmt",
    "HirParameter",
    "HirLocal",
    "HirField",
    "HirFunction",
];

/// The return shapes that make a signature an answer rather than an emission.
const FACTS: [&str; 6] = ["bool", "Option", "u64", "u32", "usize", "String"];

/// One entry per tolerated predicate, with the stamped fields it reads.
///
/// The ban is on the *signature*, because a signature is what makes
/// shape-derivation writable. A predicate over stamped scalars is not that,
/// and naming the fields is what keeps the exemption checkable: a body that
/// started walking would no longer match its own justification.
const ALLOWLIST: &[(&str, &str)] = &[
    ("should_skip_body_emission", "is_native, is_template_body"),
    ("is_replicated", "inline_hint, c_export, is_program_entry"),
    ("emits_a_body", "is_native, is_template_body"),
    (
        "is_fastcc_eligible",
        "is_native, is_program_entry, kind, read::function::address_taken",
    ),
    (
        "has_internal_linkage",
        "id — an index into the unit's role table — plus the build's linkage knob; no shape read",
    ),
    (
        "inlined_field",
        "read::class::inline_fields — CONV-002's declared addressing unpacker",
    ),
];

pub struct HirWalkerInCodegen;

impl Pass for HirWalkerInCodegen {
    fn rule(&self) -> Rule {
        Rule::HirWalkerInCodegen
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            if file.crate_name() != Some(CRATE) {
                continue;
            }
            for (name, sig, line) in signatures(&file.ast) {
                if ALLOWLIST.iter().any(|(a, _)| *a == name) {
                    continue;
                }
                let Some(node) = fact_from_hir_node(&sig) else {
                    continue;
                };
                report.push(Finding {
                    rule: Rule::HirWalkerInCodegen,
                    file: file.path.clone(),
                    line,
                    found: format!("fn {name}(… &{node} …) -> <fact>"),
                    remedy: "stamp the fact on the HIR node in the sema pass that proves \
                             it and read the field here; a lowering returning \
                             `Result<_, CodegenError>` is not a fact and is not matched"
                        .to_string(),
                });
            }
        }
    }
}

/// Every function signature in the file, production only, with its line.
fn signatures(file: &syn::File) -> Vec<(String, syn::Signature, usize)> {
    let mut out = Vec::new();
    collect_items(&file.items, &mut out);
    out
}

fn collect_items(items: &[syn::Item], out: &mut Vec<(String, syn::Signature, usize)>) {
    for item in items {
        if item_is_test_gated(item) {
            continue;
        }
        match item {
            syn::Item::Fn(f) => out.push((
                f.sig.ident.to_string(),
                f.sig.clone(),
                line_of(f.sig.ident.span()),
            )),
            syn::Item::Mod(m) => {
                if let Some((_, inner)) = &m.content {
                    collect_items(inner, out);
                }
            }
            syn::Item::Impl(i) => {
                for it in &i.items {
                    if let syn::ImplItem::Fn(f) = it {
                        if !super::impl_item_is_test_gated(it) {
                            out.push((
                                f.sig.ident.to_string(),
                                f.sig.clone(),
                                line_of(f.sig.ident.span()),
                            ));
                        }
                    }
                }
            }
            syn::Item::Trait(t) => {
                for it in &t.items {
                    if let syn::TraitItem::Fn(f) = it {
                        out.push((
                            f.sig.ident.to_string(),
                            f.sig.clone(),
                            line_of(f.sig.ident.span()),
                        ));
                    }
                }
            }
            _ => {}
        }
    }
}

/// The HIR node a fact-returning signature takes by reference, if it is one.
fn fact_from_hir_node(sig: &syn::Signature) -> Option<String> {
    if !returns_a_fact(&sig.output) {
        return None;
    }
    sig.inputs.iter().find_map(|arg| match arg {
        syn::FnArg::Typed(t) => hir_node_behind_a_reference(&t.ty),
        syn::FnArg::Receiver(_) => None,
    })
}

fn returns_a_fact(ret: &syn::ReturnType) -> bool {
    let syn::ReturnType::Type(_, ty) = ret else {
        return false;
    };
    let syn::Type::Path(p) = &**ty else {
        return false;
    };
    p.path
        .segments
        .last()
        .is_some_and(|s| FACTS.contains(&s.ident.to_string().as_str()))
}

/// The node name behind `&T` / `&'a T` / `&&T`, when `T` names an HIR node.
/// The lifetime and the module path in front of the type are structure here,
/// not two more alternatives to remember.
fn hir_node_behind_a_reference(ty: &syn::Type) -> Option<String> {
    match ty {
        syn::Type::Reference(r) => hir_node_behind_a_reference(&r.elem).or_else(|| {
            let syn::Type::Path(p) = &*r.elem else {
                return None;
            };
            let last = p.path.segments.last()?.ident.to_string();
            NODES.contains(&last.as_str()).then_some(last)
        }),
        _ => None,
    }
}
