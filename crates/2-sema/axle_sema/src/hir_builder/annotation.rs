//! The `@name` annotations a **declaration** may carry, and what becomes of
//! the ones that are not here.
//!
//! Pipeline role: the parser accepts any `@name(…)` and hangs it on the
//! declaration as an [`Annotation`](axle_ast::Annotation). Deciding what a name
//! *means* is sema's job, and this module is the list of names it decides
//! about. One `pub(crate) const` each, spelled once, so a rename is a compile
//! error rather than a silent no-op at one of the readers (CONV-005's rule,
//! applied to the surface vocabulary instead of to ABI symbols).
//!
//! Who reads which:
//!
//! | name | read by | becomes |
//! |---|---|---|
//! | [`TARGET`] | `passes::target_filter` | the declaration survives this build, or is removed before any name is registered |
//! | [`LINK_NAME`] | `function::extract_link_name` | `HirFunction::link_name` |
//! | [`FAST`] / [`STRICT`] | `function::fp_mode` | `HirFunction::fp_mode` |
//! | [`UPSERT`] | `function::upsert_role` | `HirFunction::upsert_role` |
//! | [`PACKED`] | `type_def::layout_decl` | the record's layout refuses padding |
//!
//! # What happens to every other annotation
//!
//! It is dropped. The HIR has no attribute storage: nothing downstream of
//! lowering can be handed an annotation, so an `@name` this table does not
//! list is parsed, carried as far as the AST, and then simply not read by
//! anyone. There is no diagnostic, because nothing looks.
//!
//! That is worth stating plainly rather than leaving to be discovered: a
//! misspelling (`@fastmath`, `@packd`) compiles, produces a program with the
//! default behaviour, and reads exactly like an annotation that was honoured.
//! The two ways out are a closed vocabulary checked at parse time, or
//! attribute storage on the HIR; neither exists.
//!
//! Loop hints (`@vectorize`, `@unroll`) are **not** in this family. They sit on
//! a statement, not a declaration, and the parser reads them straight into the
//! loop's own HIR payload — so they are carried by the node they annotate and
//! never pass through [`Annotation`](axle_ast::Annotation) at all.

/// `@target(os = …, arch = …)` — the port rule at declaration granularity.
pub(crate) const TARGET: &str = "target";

/// `@link_name("symbol")` — the exact LLVM symbol a native declaration binds
/// to, in place of the standard mangling.
pub(crate) const LINK_NAME: &str = "link_name";

/// `@fast` — opt the function's floating-point arithmetic into `reassoc` /
/// `nnan` / …
pub(crate) const FAST: &str = "fast";

/// `@strict` — pin the function to strict IEEE-754, refusing even the default
/// fma contraction.
pub(crate) const STRICT: &str = "strict";

/// `@upsert("…")` — the part a container method plays in its own
/// lookup-then-update, read by `hir_passes::upsert_idiom`.
pub(crate) const UPSERT: &str = "upsert";

/// `@packed` — the record refuses padding.
///
/// Re-exported rather than redeclared: its canonical home is beside the
/// [`Annotation`](axle_ast::Annotation) type it qualifies, and a second
/// spelling here would be the drift this module exists to prevent. The
/// re-export is what lets a reader find the whole recognised vocabulary in one
/// place anyway.
pub(crate) use axle_ast::PACKED;
