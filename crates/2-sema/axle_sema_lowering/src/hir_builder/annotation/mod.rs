//! The `@<name>` annotations a declaration may carry: Axle's policy over the
//! kernel's annotation engine (`axle_sema_kernel::annotation`).
//!
//! Pipeline role: the parser accepts any `@<name>(…)` and hangs it on the
//! declaration as an [`Annotation`](axle_ast::declaration::Annotation). Deciding what it
//! *means* is sema's, and it is decided in one place: the engine holds every
//! annotation to its spec in [`vocabulary`] — known name, a site it concerns
//! ([`Site`]), a value of the right shape, no contradiction — and
//! `pre_passes::annotation_check` reports whatever it refuses, before any name is
//! registered. The lowerings then [`read`] the values through the same
//! resolution, so none of them decodes an annotation on its own and none can
//! honour one the check refused.
//!
//! Both doors hold a source to the one [`Vocabulary`] its compilation names
//! (`LoweringOptions::annotations`): a program's, or the stdlib's — the
//! program's with what only the stdlib may write registered on top.
//!
//! Who reads which:
//!
//! | name | shape | read by | becomes |
//! |---|---|---|---|
//! | [`TARGET`] | free | `pre_passes::target_filter` | the declaration survives this build, or is removed before any name is registered |
//! | [`LINK`] | fields | [`DeclaredBinding`], for `function::declared` and `pre_passes::declared_bindings` | `HirFunction::link_symbol`, and the stdlib prediscovery's `HirFunctionExport::link_symbol` |
//! | [`FLOAT`] | axis | `function::declared` | `HirFunction::fp_mode` |
//! | [`HEAT`] | axis | `function::declared` | `HirFunction::heat` |
//! | [`INLINE`] | axis | `function::declared` | `HirFunction::inline_request` |
//! | [`WAIT`] | axis | [`DeclaredBinding`], for `function::declared` and `pre_passes::declared_bindings` | `HirFunction::wait`, `HirFunctionExport::wait` — the stdlib's alone, on a native alone |
//! | [`UPSERT`] | free | `function::upsert_role` | `HirFunction::upsert_role` |
//! | [`LAYOUT`] | axis | `type_def::layout_decl` | the record's layout refuses padding |
//! | [`DERIVE`](axle_ast::declaration::DERIVE) | free | *(the parser, before sema starts)* | synthesised methods + trait conformance |
//!
//! # The shapes
//!
//! An **axis** answers one question with one bare word from a closed set, the words
//! being its HIR value's own ([`AnnotationValue`](axle_hir::program::AnnotationValue)); a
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

mod binding;
mod members;
mod report;
mod resolve;
mod site;
mod vocabulary;

pub use binding::DeclaredBinding;
pub(crate) use members::{field_annotations, methods};
pub(crate) use report::dedup_repeated;
pub(crate) use resolve::{axis, check, read};
pub(crate) use site::Site;
pub(crate) use vocabulary::{Vocabulary, FLOAT, HEAT, INLINE, LAYOUT, LINK, TARGET, UPSERT, WAIT};
