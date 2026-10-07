//! The annotations Axle gives meaning to, as the engine's table — one
//! [`Spec`] each: the name, the sites it concerns, the shape of its value,
//! and the line an editor shows for it.
//!
//! The names are spelled once, in `axle_ast`, beside the [`Annotation`] type
//! they qualify; an axis's words are its HIR value's own
//! ([`AnnotationValue::WORDS`]). This table is the only list of either: the
//! checker, the readers, the E0011 hint and the editor's completion all read
//! it.
//!
//! [`Annotation`]: axle_ast::Annotation

use std::sync::OnceLock;

use axle_ast::{DERIVE, LINK_FIELDS};
use axle_hir::{AnnotationValue, FpMode, Heat, InlineRequest, RecordPacking};

use axle_sema_kernel::annotation::{Registry, Repeat, Spec, ValueShape};

use super::site::Site;

pub(crate) use axle_ast::{FLOAT, HEAT, INLINE, LAYOUT, LINK, TARGET, UPSERT};

/// Code with a body of its own: a function or a method.
const FUNCTIONS: &[Site] = &[Site::Function, Site::Method];

/// `@target` selects any declaration and any method, never a field. The one
/// annotation an `extern` block takes: a selection said of every member is what
/// a block means, and a member's own narrows it.
const TARGETED: &[Site] = &[
    Site::Function,
    Site::ForeignFunction,
    Site::Method,
    Site::Class,
    Site::Struct,
    Site::Exception,
    Site::Enum,
    Site::Trait,
    Site::Global,
    Site::TypeAlias,
    Site::Use,
    Site::ExternBlock,
];

/// Every annotation, and where each is read.
const SPECS: &[Spec<Site>] = &[
    Spec {
        name: TARGET,
        sites: TARGETED,
        value: ValueShape::Free(Repeat::Once),
        doc: "@target(os = …, arch = …) — compile only for matching targets",
    },
    Spec {
        name: LINK,
        sites: &[Site::Function, Site::ForeignFunction],
        value: ValueShape::Fields(LINK_FIELDS),
        doc: "@link(symbol = \"…\") — how a declaration binds outside the program",
    },
    Spec {
        name: FLOAT,
        sites: FUNCTIONS,
        value: ValueShape::OneOf(FpMode::WORDS),
        doc: "@float(fast | strict | contract) — floating-point mode of this function",
    },
    Spec {
        name: HEAT,
        sites: FUNCTIONS,
        value: ValueShape::OneOf(Heat::WORDS),
        doc: "@heat(cold) — this function runs rarely: keep it out of line",
    },
    Spec {
        name: INLINE,
        sites: FUNCTIONS,
        value: ValueShape::OneOf(InlineRequest::WORDS),
        doc: "@inline(always | never) — what this function asks of inlining",
    },
    Spec {
        name: LAYOUT,
        sites: &[Site::Class, Site::Struct],
        value: ValueShape::OneOf(RecordPacking::WORDS),
        doc: "@layout(packed) — no padding between fields of an extern record",
    },
    Spec {
        name: UPSERT,
        sites: &[Site::Method],
        value: ValueShape::Free(Repeat::Once),
        doc: "@upsert(\"role\") — role in a keyed container's lookup-then-update",
    },
    Spec {
        name: DERIVE,
        sites: &[Site::Class],
        value: ValueShape::Free(Repeat::Accumulates),
        doc: "@derive(Trait, …) — synthesise trait impls",
    },
];

/// The engine's registry over [`SPECS`], built once.
pub(crate) fn registry() -> &'static Registry<Site> {
    static REGISTRY: OnceLock<Registry<Site>> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        Registry::new(SPECS).expect("the built-in table names each annotation once")
    })
}

/// Every annotation as `@a, @b, …`, for a diagnostic's hint: the list a user
/// reads is the list checked.
pub(crate) fn known_list() -> String {
    registry()
        .specs()
        .map(|spec| format!("@{}", spec.name))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Every annotation's name and its one-line description, for an editor.
pub fn declaration_annotations() -> impl Iterator<Item = (&'static str, &'static str)> {
    registry().specs().map(|spec| (spec.name, spec.doc))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_registry_built_in_table_builds() {
        assert_eq!(registry().specs().count(), SPECS.len());
    }

    #[test]
    fn test_known_list_names_every_annotation() {
        let list = known_list();
        for spec in SPECS {
            assert!(
                list.contains(&format!("@{}", spec.name)),
                "`{list}` must mention `@{}`",
                spec.name
            );
        }
    }
}
