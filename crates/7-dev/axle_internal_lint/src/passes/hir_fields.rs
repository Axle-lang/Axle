//! The field names the HIR node structs declare, read from `axle_hir` itself.
//!
//! Three rules ask a question whose subject is a field of `HirLocal` /
//! `HirParameter` / `HirFunction` — the `EmitState` mirror of a stamped fact
//! (CONV-004), the reading-surface confinement that keeps every such read
//! behind `axle_codegen_lowering/src/read/` (CONV-001), and the write confinement that keeps
//! a stamped fact behind its setter (CONV-040). Each derives its subject here
//! rather than carrying a list: a hand-kept list is the same failure one level
//! up, because the day a stamp lands on `HirLocal` the list would not know and
//! the rule would pass over the very drift it exists to catch.
//!
//! The write confinement also covers the stamps an expression payload carries
//! ([`PAYLOAD_STRUCTS`]): the access an `HirExprKind::Index(i)` binds, and the
//! fields an `HirLValue::Index { check, .. }` pattern binds. Those are reached
//! through a pattern, never through an accessor, so [`payload_patterns`] reads
//! which enum variants carry them out of `axle_hir` too.
//!
//! The write confinement reads one more place: the fact groups `axle_hir_core`
//! declares ([`FACT_GROUP_STRUCTS`]), whose `set_<fact>` doors sit beside the
//! struct in the vocabulary crate. The doors are read there; the writes are
//! asked of `axle_sema*` and `axle_hir`, as for every other subject.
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

use std::collections::{BTreeMap, BTreeSet};

use super::item_is_test_gated;
use crate::corpus::Corpus;

/// The structs whose fields codegen must read through the reading surface, and
/// must never mirror on its own state.
pub(crate) const NODE_STRUCTS: [&str; 3] = ["HirLocal", "HirParameter", "HirFunction"];

/// The expression payloads whose stamps are written through a setter: a
/// struct reached as the field of an `HirExprKind` variant, and an enum whose
/// variant fields a struct pattern binds.
///
/// Kept apart from [`NODE_STRUCTS`], which the two read rules and the mirror
/// rule share: a payload's fields are read everywhere a lowerer dispatches on
/// the node, and only the write is confined.
pub(crate) const PAYLOAD_STRUCTS: [&str; 2] = ["HirIndexExpr", "HirLValue"];

/// The structs of `axle_hir_core` that group the stamps of one operation behind
/// a node's accessor (`HirArithBinary::div_mut`), so the write door lives with
/// the struct in the vocabulary crate rather than in `axle_hir`.
///
/// Kept apart from [`NODE_STRUCTS`] for the same reason [`PAYLOAD_STRUCTS`] is:
/// only the write is confined, and a group's fields are read wherever a lowerer
/// asks about the operation.
pub(crate) const FACT_GROUP_STRUCTS: [&str; 1] = ["DivFacts"];

/// The field that *addresses* a node rather than saying anything about it.
///
/// All three structs declare it, and it is what the reading surface's own
/// functions take as their argument (`read::function::purity(cg, f.id)`): the
/// rule covers what a node says, not where it is. Flagging it would demand
/// ceremony to reach the door the rule points at.
const ADDRESS_FIELD: &str = "id";

const HIR_CRATE: &str = "axle_hir";

const HIR_CORE_CRATE: &str = "axle_hir_core";

/// The prefix a setter carries: `set_uses_arena` declares `uses_arena` a fact
/// whose only write door is that method.
const SETTER_PREFIX: &str = "set_";

/// The facts a node struct or a payload declares a setter for — the fields
/// named by its `set_<fact>` methods. On a payload enum the setter carries the
/// variant too: `set_<variant>_<field>`, so `set_index_check` names `check`.
///
/// Derived rather than listed, for the reason the field names above are: the
/// setter *is* the declaration (CONV-040), so a fact that gains one joins the
/// write confinement the day it is written, and no list has to be kept in step.
/// A field with no setter is a field the rule has nothing to say about — either
/// a source fact the builder states once, or a fact no pass concludes.
///
/// Returns the same three answers as [`node_field_names`], for the same reason.
pub(crate) fn stamped_fact_names(corpus: &Corpus) -> Option<BTreeSet<String>> {
    let items = hir_items(corpus)?;
    let enum_variants = payload_enum_variants(&items);
    let core_items = crate_items(corpus, HIR_CORE_CRATE).unwrap_or_default();
    let mut out = BTreeSet::new();
    for item in items.iter().chain(&core_items) {
        let syn::Item::Impl(imp) = item else {
            continue;
        };
        // Only an inherent impl declares the type's own write doors; a trait
        // impl's `set_…` is some other contract.
        if imp.trait_.is_some() {
            continue;
        }
        let Some(target) = impl_target(&imp.self_ty) else {
            continue;
        };
        let declared = imp.items.iter().filter_map(|member| match member {
            syn::ImplItem::Fn(f) => Some(f.sig.ident.to_string()),
            _ => None,
        });
        for name in declared {
            let Some(rest) = name.strip_prefix(SETTER_PREFIX) else {
                continue;
            };
            if let Some(fact) = declared_fact(&target, rest, &enum_variants) {
                out.insert(fact.to_string());
            }
        }
    }
    Some(out)
}

/// Every production item of `axle_hir`, nested modules flattened in, or `None`
/// when the corpus does not hold the crate.
fn hir_items(corpus: &Corpus) -> Option<Vec<&syn::Item>> {
    crate_items(corpus, HIR_CRATE)
}

/// Every production item of the crate `name`, nested modules flattened in, or
/// `None` when the corpus does not hold the crate.
fn crate_items<'a>(corpus: &'a Corpus, name: &str) -> Option<Vec<&'a syn::Item>> {
    let mut found_crate = false;
    let mut items: Vec<&syn::Item> = Vec::new();
    for file in corpus.production() {
        if file.crate_name() == Some(name) {
            found_crate = true;
            flatten(&file.ast.items, &mut items);
        }
    }
    found_crate.then_some(items)
}

/// The fact a setter of `target` named `set_<rest>` declares, if `target` is
/// one the rule covers.
fn declared_fact<'a>(
    target: &str,
    rest: &'a str,
    enum_variants: &BTreeMap<String, Vec<String>>,
) -> Option<&'a str> {
    if NODE_STRUCTS.contains(&target) || FACT_GROUP_STRUCTS.contains(&target) {
        return Some(rest);
    }
    if !PAYLOAD_STRUCTS.contains(&target) {
        return None;
    }
    match enum_variants.get(target) {
        // The longest variant prefix wins: `set_index_range_check` belongs to
        // `IndexRange`, not to `Index` with a fact named `range_check`.
        //
        // A setter naming no variant is still a declaration: it joins the rule
        // under its whole name, which over-reports a write rather than letting
        // the fact it names go unconfined.
        Some(variants) => variants
            .iter()
            .filter_map(|variant| rest.strip_prefix(&format!("{}_", snake_case(variant))))
            .min_by_key(|fact| fact.len())
            .or(Some(rest)),
        None => Some(rest),
    }
}

/// Every non-test item of a file, nested modules flattened in.
fn flatten<'a>(items: &'a [syn::Item], out: &mut Vec<&'a syn::Item>) {
    for item in items {
        if item_is_test_gated(item) {
            continue;
        }
        if let syn::Item::Mod(m) = item {
            if let Some((_, inner)) = &m.content {
                flatten(inner, out);
            }
            continue;
        }
        out.push(item);
    }
}

/// The variant names of each [`PAYLOAD_STRUCTS`] type `axle_hir` declares as
/// an enum.
fn payload_enum_variants(items: &[&syn::Item]) -> BTreeMap<String, Vec<String>> {
    items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Enum(e) if PAYLOAD_STRUCTS.contains(&e.ident.to_string().as_str()) => {
                let variants = e.variants.iter().map(|v| v.ident.to_string()).collect();
                Some((e.ident.to_string(), variants))
            }
            _ => None,
        })
        .collect()
}

/// The patterns that bind a payload stamp, read off the `axle_hir` enums.
#[derive(Debug, Default)]
pub(crate) struct PayloadPatterns {
    /// `(enum, variant)` of every variant whose one positional field is a
    /// [`PAYLOAD_STRUCTS`] struct: `HirExprKind::Index(i)` binds `i` to the
    /// access whose `check` is a stamp.
    pub(crate) carriers: BTreeSet<(String, String)>,
    /// `(enum, variant)` of every variant with named fields of a
    /// [`PAYLOAD_STRUCTS`] enum: `HirLValue::Index { check, .. }` binds `check`
    /// to the stamp's own place.
    pub(crate) places: BTreeSet<(String, String)>,
}

/// The payload patterns `axle_hir` declares; empty when the corpus holds none
/// of it, so a fixture tree that is not about payloads binds nothing.
pub(crate) fn payload_patterns(corpus: &Corpus) -> PayloadPatterns {
    let items = hir_items(corpus).unwrap_or_default();
    let mut patterns = PayloadPatterns::default();
    for item in &items {
        let syn::Item::Enum(e) = item else {
            continue;
        };
        let owner = e.ident.to_string();
        let payload_enum = PAYLOAD_STRUCTS.contains(&owner.as_str());
        for variant in &e.variants {
            let key = (owner.clone(), variant.ident.to_string());
            match &variant.fields {
                syn::Fields::Unnamed(fields) => {
                    let carries = fields.unnamed.len() == 1
                        && fields
                            .unnamed
                            .first()
                            .is_some_and(|field| names_payload_struct(&field.ty));
                    if carries {
                        patterns.carriers.insert(key);
                    }
                }
                syn::Fields::Named(_) => {
                    if payload_enum {
                        patterns.places.insert(key);
                    }
                }
                syn::Fields::Unit => {}
            }
        }
    }
    patterns
}

/// Whether `ty` is a [`PAYLOAD_STRUCTS`] type, directly or boxed.
fn names_payload_struct(ty: &syn::Type) -> bool {
    let syn::Type::Path(p) = ty else {
        return false;
    };
    let Some(last) = p.path.segments.last() else {
        return false;
    };
    if PAYLOAD_STRUCTS.contains(&last.ident.to_string().as_str()) {
        return true;
    }
    let syn::PathArguments::AngleBracketed(args) = &last.arguments else {
        return false;
    };
    last.ident == "Box"
        && args.args.iter().any(|arg| match arg {
            syn::GenericArgument::Type(inner) => names_payload_struct(inner),
            _ => false,
        })
}

/// `Index` → `index`, `ArrayCopy` → `array_copy`: a variant as a setter spells
/// it.
fn snake_case(ident: &str) -> String {
    let mut out = String::with_capacity(ident.len() + 4);
    for (i, ch) in ident.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

/// The last segment of an impl's self type.
fn impl_target(ty: &syn::Type) -> Option<String> {
    let syn::Type::Path(p) = ty else {
        return None;
    };
    p.path.segments.last().map(|s| s.ident.to_string())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_declared_fact_variant_sharing_a_prefix_takes_the_longest() {
        let variants = BTreeMap::from([(
            "HirLValue".to_string(),
            vec!["Index".to_string(), "IndexRange".to_string()],
        )]);
        let fact = declared_fact("HirLValue", "index_range_check", &variants);
        assert_eq!(fact, Some("check"));
    }
}
