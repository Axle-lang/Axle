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
//! # One question of the signature
//!
//! A signature is the shape a text form has the least grip on. A formatter
//! breaks one past the width, so its parameters and its return type need not
//! share a line at all; and the same declaration is written with or without a
//! visibility modifier, with or without a lifetime on the reference, with the
//! node type bare or behind a module path. Each of those is a separate
//! alternative to a pattern, and a hole until somebody names it.
//!
//! Asked of the parsed signature it is one question: does a parameter's type
//! reference an HIR node, and is the return type one of the fact shapes.
//!
//! # The reading surface is the door
//!
//! A fact-shaped signature *inside* `hir_codegen/read/` is the reader being
//! declared — the folder's whole purpose is one function per stamped fact, and
//! its documentation already says so. This rule and the confinement rows share
//! [`READING_SURFACE_DOOR`] as the door, so a reader is not indicted by the
//! sibling of the rule that concedes it.

use syn::{FnArg, ImplItem, Item, ReturnType, TraitItem, Type};

use super::confine::READING_SURFACE_DOOR;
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
/// starts walking stops matching its own justification.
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
        "decl_conv",
        "is_fastcc_eligible — the allowlisted predicate above, and nothing else",
    ),
    (
        "attr",
        "inline_hint — sema's stamp, read through an exhaustive match",
    ),
    (
        "promised_layout",
        "abi_attrs.nonnull, plus `ty` — the type a slot's LLVM layout comes \
         from, which CONV-001 draws outside the ban",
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
            // A fact-shaped signature here is the reader being declared, not a
            // lowerer deriving a fact (see the module docs and
            // [`READING_SURFACE_DOOR`]).
            if file
                .path
                .to_string_lossy()
                .replace('\\', "/")
                .contains(READING_SURFACE_DOOR)
            {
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
            Item::Fn(f) => out.push((
                f.sig.ident.to_string(),
                f.sig.clone(),
                line_of(f.sig.ident.span()),
            )),
            Item::Mod(m) => {
                if let Some((_, inner)) = &m.content {
                    collect_items(inner, out);
                }
            }
            Item::Impl(i) => {
                for it in &i.items {
                    if let ImplItem::Fn(f) = it {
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
            Item::Trait(t) => {
                for it in &t.items {
                    if let TraitItem::Fn(f) = it {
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
        FnArg::Typed(t) => hir_node_behind_a_reference(&t.ty),
        FnArg::Receiver(_) => None,
    })
}

fn returns_a_fact(ret: &syn::ReturnType) -> bool {
    let ReturnType::Type(_, ty) = ret else {
        return false;
    };
    let Type::Path(p) = &**ty else {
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
        Type::Reference(r) => hir_node_behind_a_reference(&r.elem).or_else(|| {
            let Type::Path(p) = &*r.elem else {
                return None;
            };
            let last = p.path.segments.last()?.ident.to_string();
            NODES.contains(&last.as_str()).then_some(last)
        }),
        _ => None,
    }
}
