//! The `@<name>` annotations a declaration may carry: Axle's policy over the
//! kernel's annotation engine (`axle_sema_kernel::annotation`).
//!
//! Pipeline role: the parser accepts any `@<name>(…)` and hangs it on the
//! declaration as an [`Annotation`](axle_ast::Annotation); what it *means* is
//! sema's, decided in one place. The engine holds every annotation to its spec in
//! [`vocabulary`] — known name, a site it concerns ([`Site`]), a value of the right
//! shape, no contradiction — and `passes::annotation_check` reports whatever it
//! refuses, before any name is registered. The lowerings then [`read`] the values
//! through the same resolution, so none decodes an annotation on its own and none
//! can honour one the check refused.
//!
//! Who reads which:
//!
//! | name | shape | read by | becomes |
//! |---|---|---|---|
//! | [`TARGET`] | free | `passes::target_filter` | the declaration survives this build, or is removed before any name is registered |
//! | [`LINK`] | fields | `function::declared` | `HirFunction::link_symbol` |
//! | [`FLOAT`] | axis | `function::declared` | `HirFunction::fp_mode` |
//! | [`HEAT`] | axis | `function::declared` | `HirFunction::heat` |
//! | [`INLINE`] | axis | `function::declared` | `HirFunction::inline_request` |
//! | [`UPSERT`] | free | `function::upsert_role` | `HirFunction::upsert_role` |
//! | [`LAYOUT`] | axis | `type_def::layout_decl` | the record's layout refuses padding |
//! | [`DERIVE`](axle_ast::DERIVE) | free | *(the parser, before sema starts)* | synthesised methods + trait conformance |
//!
//! # The shapes
//!
//! An **axis** answers one question with one bare word from a closed set, the words
//! being its HIR value's own ([`AnnotationValue`](axle_hir::AnnotationValue)); a
//! value written as a name of its own (`@fast`, `@cold`) is refused like any unknown
//! name, the suggestion being the axis form. **Fields** are optional, named facts
//! about one relation (`@link(symbol = "write")`). A **free** annotation keeps its
//! own grammar and its own reader.
//!
//! # What is refused
//!
//! A name outside the table is E0011, a site it does not concern E0012, a word the
//! axis does not have or a field the annotation does not name also E0011, and a
//! malformed or contradictory one E0001 — a free annotation written twice among
//! them, unless it accumulates (`@derive`). The HIR carries no attribute storage,
//! so without the check a misspelling would compile to the default behaviour and
//! read like an honoured annotation. Loop hints (`@vectorize`, `@unroll`) are not in
//! this family: the parser reads them straight into the loop statement's AST node,
//! never through `Annotation`.

mod members;
mod report;
mod resolve;
mod site;
mod vocabulary;

pub(crate) use members::{field_annotations, method_annotations};
pub(crate) use report::dedup_repeated;
pub(crate) use resolve::{axis, check, read};
pub(crate) use site::Site;
pub use vocabulary::declaration_annotations;
pub(crate) use vocabulary::{FLOAT, HEAT, INLINE, LAYOUT, LINK, TARGET, UPSERT};
