//! Classify free functions: plain free functions vs class-construction
//! factories.
//!
//! A pure-Axle generic container (`HashMap<K, V>`, `HashSet<T>`,
//! `ArrayList<T>`) ships one `new` factory shim per supported type
//! instantiation, each returning `C<concrete>`. Rendered verbatim they
//! flood the Free-functions section with a dozen near-identical entries
//! whose mangled names (`__hashmap_new_i32_i32`) are noise. Instead we
//! recognise them **structurally** — a free function whose return type
//! is an instantiation `C<…>` of a generic class `C` declared in the
//! module is one of `C`'s constructors — and route them to the class's
//! Constructor section (see [`super::decl`]). No reliance on the
//! `__…_new` naming.
//!
//! Entry invariant: the module's extracted free functions + classes.
//! Exit invariant: the free functions to render as-is, plus the
//! construction factories grouped by target class.

use std::collections::{HashMap, HashSet};

use super::util::SignatureParts;
use crate::extract::{Class, Function};

/// A class's construction entry points, recovered from the module's
/// factory shims. Rendered as the class's Constructor section.
pub(super) struct FactoryCtor<'a> {
    /// Concrete instantiations the factory family supports, in source
    /// order — e.g. `["HashMap<i32, i32>", "HashMap<i32, i64>", …]`.
    pub(super) instantiations: Vec<String>,
    /// Doc block shared by the family (it sits on the first shim).
    pub(super) doc: &'a [String],
}

/// Split free functions into the ones rendered under "Free functions"
/// and the construction factories grouped by their target class name.
pub(super) fn classify_free_functions<'a>(
    fns: &'a [Function],
    classes: &'a [Class],
) -> (Vec<&'a Function>, HashMap<String, FactoryCtor<'a>>) {
    let generic_classes: HashSet<&str> = classes
        .iter()
        .filter(|c| !c.generics.is_empty())
        .map(|c| c.name.as_str())
        .collect();

    let mut plain: Vec<&Function> = Vec::new();
    let mut factories: HashMap<String, FactoryCtor> = HashMap::new();
    for f in fns {
        let ret = SignatureParts::parse(&f.signature, f.native)
            .ret_ty()
            .to_string();
        match instantiated_class(&ret) {
            Some(base) if generic_classes.contains(base) => {
                let entry = factories.entry(base.to_string()).or_insert(FactoryCtor {
                    instantiations: Vec::new(),
                    doc: &[],
                });
                entry.instantiations.push(ret.clone());
                // The first shim carrying prose owns the family's doc.
                if entry.doc.is_empty() && !f.doc.is_empty() {
                    entry.doc = &f.doc;
                }
            }
            _ => plain.push(f),
        }
    }
    (plain, factories)
}

/// Base name of a generic instantiation `Base<…>`, or `None` when the
/// type carries no type arguments (a bare class / primitive return is
/// not a monomorphisation factory).
fn instantiated_class(ret: &str) -> Option<&str> {
    let lt = ret.find('<')?;
    let base = ret[..lt].trim();
    (!base.is_empty()).then_some(base)
}
