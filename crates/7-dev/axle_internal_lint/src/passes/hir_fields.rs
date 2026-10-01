//! The field names the HIR node structs declare, read from `axle_hir` itself.
//!
//! Three rules ask a question whose subject is a field of `HirLocal` /
//! `HirParameter` / `HirFunction` — the `EmitState` mirror of a stamped fact
//! (CONV-004), the reading-surface confinement that keeps every such read
//! behind `hir_codegen/read/` (CONV-001), and the write confinement that keeps
//! a stamped fact behind its setter (CONV-040). Each derives its subject here
//! rather than carrying a list: a hand-kept list is the same failure one level
//! up, because the day a stamp lands on `HirLocal` the list would not know and
//! the rule would pass over the very drift it exists to catch.
//!
//! This is the pattern the fact-call rule already uses for the helpers it
//! derives: the names are read out of L0, never spelled here.
//!
//! Entry: the corpus. Exit: the field names the node structs declare, wrapped in
//! three distinct answers —
//!
//! * `Some(names)` — `axle_hir` is in the corpus; `names` is what its node
//!   structs declare (possibly empty if the structs were renamed away).
//! * `None` — no source of `axle_hir` was read at all. A fixture tree that is
//!   not about this subject, so a caller keeps whatever seed it carries rather
//!   than treating the absence as an empty subject.

use std::collections::BTreeSet;

use super::item_is_test_gated;
use crate::corpus::Corpus;

/// The structs whose fields codegen must read through the reading surface, and
/// must never mirror on its own state.
pub(crate) const NODE_STRUCTS: [&str; 3] = ["HirLocal", "HirParameter", "HirFunction"];

/// The field that *addresses* a node rather than saying anything about it.
///
/// All three structs declare it, and it is what the reading surface's own
/// functions take as their argument (`read::function::purity(cg, f.id)`): the
/// rule covers what a node says, not where it is. Flagging it would demand
/// ceremony to reach the door the rule points at.
const ADDRESS_FIELD: &str = "id";

const HIR_CRATE: &str = "axle_hir";

/// The prefix a setter carries: `set_may_throw` declares `may_throw` a fact
/// whose only write door is that method.
const SETTER_PREFIX: &str = "set_";

/// The facts a node struct declares a setter for — the fields named by its
/// `set_<fact>` methods.
///
/// Derived rather than listed, for the reason the field names above are: the
/// setter *is* the declaration (CONV-040), so a fact that gains one joins the
/// write confinement the day it is written, and no list has to be kept in step.
/// A field with no setter is a field the rule has nothing to say about — either
/// a source fact the builder states once, or a fact no pass concludes.
///
/// Returns the same three answers as [`node_field_names`], for the same reason.
pub(crate) fn stamped_fact_names(corpus: &Corpus) -> Option<BTreeSet<String>> {
    let mut found_crate = false;
    let mut out = BTreeSet::new();
    for file in corpus.production() {
        if file.crate_name() != Some(HIR_CRATE) {
            continue;
        }
        found_crate = true;
        collect_setters(&file.ast.items, &mut out);
    }
    found_crate.then_some(out)
}

fn collect_setters(items: &[syn::Item], out: &mut BTreeSet<String>) {
    for item in items {
        if item_is_test_gated(item) {
            continue;
        }
        match item {
            syn::Item::Impl(imp) => {
                // Only an inherent impl on a node struct declares the node's own
                // write doors; a trait impl's `set_…` is some other contract.
                if imp.trait_.is_some() || !impl_target_is_node(&imp.self_ty) {
                    continue;
                }
                for member in &imp.items {
                    let syn::ImplItem::Fn(f) = member else {
                        continue;
                    };
                    let name = f.sig.ident.to_string();
                    if let Some(fact) = name.strip_prefix(SETTER_PREFIX) {
                        out.insert(fact.to_string());
                    }
                }
            }
            syn::Item::Mod(m) => {
                if let Some((_, inner)) = &m.content {
                    collect_setters(inner, out);
                }
            }
            _ => {}
        }
    }
}

/// Whether an impl's self type names one of [`NODE_STRUCTS`].
fn impl_target_is_node(ty: &syn::Type) -> bool {
    let syn::Type::Path(p) = ty else {
        return false;
    };
    p.path
        .segments
        .last()
        .is_some_and(|s| NODE_STRUCTS.contains(&s.ident.to_string().as_str()))
}

/// The field names the node structs declare. See the module doc for the three
/// answers this can return.
pub(crate) fn node_field_names(corpus: &Corpus) -> Option<BTreeSet<String>> {
    let mut found_crate = false;
    let mut out = BTreeSet::new();
    for file in corpus.production() {
        if file.crate_name() != Some(HIR_CRATE) {
            continue;
        }
        found_crate = true;
        collect(&file.ast.items, &mut out);
    }
    found_crate.then_some(out)
}

/// The words a field name is made of — `_`-separated, lower-cased, as a set.
///
/// A set rather than a sequence because a mirror reorders and qualifies the
/// words it borrows: `nonneg_locals` is mirrored as `nonneg_by_local`, and the
/// fact named is the same whichever word moved where.
pub(crate) fn name_words(name: &str) -> BTreeSet<String> {
    name.split('_')
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

fn collect(items: &[syn::Item], out: &mut BTreeSet<String>) {
    for item in items {
        // A test-gated struct is not part of the node's contract: its fields
        // would widen the subject with names no production read can carry.
        if item_is_test_gated(item) {
            continue;
        }
        match item {
            syn::Item::Struct(s) => {
                let name = s.ident.to_string();
                if !NODE_STRUCTS.contains(&name.as_str()) {
                    continue;
                }
                for field in &s.fields {
                    if let Some(id) = &field.ident {
                        if id != ADDRESS_FIELD {
                            out.insert(id.to_string());
                        }
                    }
                }
            }
            syn::Item::Mod(m) => {
                if let Some((_, inner)) = &m.content {
                    collect(inner, out);
                }
            }
            _ => {}
        }
    }
}
