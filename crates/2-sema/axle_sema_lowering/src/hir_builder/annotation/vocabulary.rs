//! The annotations Axle gives meaning to, as the engine's table — one
//! [`Spec`] each: the name, the sites it concerns, the shape of its value,
//! and the line an editor shows for it — and the two [`Vocabulary`] values a
//! source is held to.
//!
//! The names are spelled once, in `axle_ast`, beside the [`Annotation`] type
//! they qualify; an axis's words are its HIR value's own
//! ([`AnnotationValue::WORDS`]). This table is the only list of either: the
//! checker, the readers, the E0011 hint and the editor's completion all read
//! it.
//!
//! Some annotations state a fact only the runtime's own code can vouch for
//! (`@wait(parks)`): to a program they do not exist. The stdlib's vocabulary is
//! the program's with those registered on top, so a stdlib module is refused
//! everything a program is.
//!
//! [`Annotation`]: axle_ast::declaration::Annotation

use std::sync::OnceLock;

use axle_hir_core::ty::RecordPacking;
use axle_hir_core::verdict::{FpMode, Heat, InlineRequest, Wait};

use axle_ast::declaration::{DERIVE, LINK_FIELDS};
use axle_hir::program::AnnotationValue;

use axle_sema_kernel::annotation::{Registry, Repeat, Spec, ValueShape};

use super::site::Site;

pub(crate) use axle_ast::declaration::{FLOAT, HEAT, INLINE, LAYOUT, LINK, TARGET, UPSERT, WAIT};

/// `@float`, `@heat` and `@inline`: a function with a body, and any method, a native one
/// included.
const FUNCTIONS: &[Site] = &[Site::Function, Site::Method, Site::ForeignMethod];

/// `@target` selects any declaration and any method, never a field. The one
/// annotation an `extern` block takes: a selection said of every member is what
/// a block means, and a member's own narrows it.
const TARGETED: &[Site] = &[
    Site::ExternBlock,
    Site::Function,
    Site::ForeignFunction,
    Site::Method,
    Site::ForeignMethod,
    Site::Class,
    Site::Struct,
    Site::Exception,
    Site::Enum,
    Site::Trait,
    Site::Global,
    Site::TypeAlias,
    Site::Use,
];

/// A declaration with no body: a symbol defined outside the program, whose
/// behaviour only its declaration can state.
const NATIVES: &[Site] = &[Site::ForeignFunction, Site::ForeignMethod];

/// Every annotation a program may write, and where each is read.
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
        doc: "@inline(always | never) — fold this function into every caller, or never",
    },
    Spec {
        name: LAYOUT,
        sites: &[Site::Class, Site::Struct],
        value: ValueShape::OneOf(RecordPacking::WORDS),
        doc: "@layout(packed) — no padding between fields of an extern record",
    },
    Spec {
        name: UPSERT,
        sites: &[Site::Method, Site::ForeignMethod],
        value: ValueShape::Free(Repeat::Once),
        doc: "@upsert(\"role\") — role in a keyed container's lookup-then-update",
    },
    Spec {
        name: DERIVE,
        sites: &[Site::Class, Site::Struct, Site::Enum],
        value: ValueShape::Free(Repeat::Accumulates),
        doc: "@derive(Trait, …) — synthesise trait impls",
    },
];

/// The annotations only the stdlib may write. `@wait` sits on a native alone:
/// a body's waits are read off the calls it makes.
const STDLIB_SPECS: &[Spec<Site>] = &[Spec {
    name: WAIT,
    sites: NATIVES,
    value: ValueShape::OneOf(Wait::WORDS),
    doc: "@wait(parks) — calling this may park the calling task until something releases it",
}];

/// The annotations one source may write — a program's, or the stdlib's — as
/// the engine's registry. `Copy`: two exist, each built once and shared.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Vocabulary {
    registry: &'static Registry<Site>,
}

impl Vocabulary {
    /// What a program may write.
    pub(crate) fn program() -> Self {
        static PROGRAM: OnceLock<Registry<Site>> = OnceLock::new();
        Self {
            registry: PROGRAM.get_or_init(|| {
                Registry::new(SPECS).expect("the built-in table names each annotation once")
            }),
        }
    }

    /// What a stdlib module may write: the program's registry, cloned, with
    /// the stdlib's own specs on top — a superset by construction.
    pub(crate) fn stdlib() -> Self {
        static STDLIB: OnceLock<Registry<Site>> = OnceLock::new();
        Self {
            registry: STDLIB.get_or_init(|| {
                let mut registry = Self::program().registry.clone();
                for spec in STDLIB_SPECS {
                    registry
                        .register(*spec)
                        .expect("the stdlib's table names no annotation the program's does");
                }
                registry
            }),
        }
    }

    /// The engine's registry behind this vocabulary.
    pub(super) fn registry(self) -> &'static Registry<Site> {
        self.registry
    }

    /// Every annotation this vocabulary holds, as `@a, @b, …`, for a
    /// diagnostic's hint: the list a user reads is the list checked.
    pub(crate) fn known_list(self) -> String {
        self.registry
            .specs()
            .map(|spec| format!("@{}", spec.name))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Every annotation this vocabulary holds, with its one-line description,
    /// for an editor.
    pub(crate) fn described(self) -> impl Iterator<Item = (&'static str, &'static str)> {
        self.registry.specs().map(|spec| (spec.name, spec.doc))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vocabulary_built_in_tables_build() {
        assert_eq!(
            Vocabulary::program().registry().specs().count(),
            SPECS.len()
        );
        assert_eq!(
            Vocabulary::stdlib().registry().specs().count(),
            SPECS.len() + STDLIB_SPECS.len()
        );
    }

    /// The stdlib's vocabulary extends a program's and changes none of it, so
    /// a stdlib module is refused whatever a program is.
    #[test]
    fn test_vocabulary_stdlib_holds_every_program_annotation_unchanged() {
        let stdlib = Vocabulary::stdlib().registry();
        for spec in Vocabulary::program().registry().specs() {
            assert_eq!(
                stdlib.spec(spec.name),
                Some(spec),
                "`@{}` differs",
                spec.name
            );
        }
    }

    #[test]
    fn test_vocabulary_program_holds_no_stdlib_annotation() {
        for spec in STDLIB_SPECS {
            assert!(
                Vocabulary::program().registry().spec(spec.name).is_none(),
                "`@{}` is the stdlib's own",
                spec.name
            );
        }
    }

    #[test]
    fn test_known_list_program_leaves_out_wait() {
        assert!(!Vocabulary::program().known_list().contains("@wait"));
        assert!(Vocabulary::stdlib().known_list().contains("@wait"));
    }

    #[test]
    fn test_described_program_leaves_out_wait() {
        assert!(Vocabulary::program()
            .described()
            .all(|(name, _)| name != WAIT));
        assert!(Vocabulary::stdlib()
            .described()
            .any(|(name, _)| name == WAIT));
    }

    #[test]
    fn test_known_list_names_every_annotation() {
        let list = Vocabulary::program().known_list();
        for spec in SPECS {
            assert!(
                list.contains(&format!("@{}", spec.name)),
                "`{list}` must mention `@{}`",
                spec.name
            );
        }
    }
}
