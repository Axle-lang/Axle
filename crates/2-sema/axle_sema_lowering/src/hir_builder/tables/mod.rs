//! The tables the AST → HIR pipeline reads, one per question asked.
//!
//! Each pass can express its phase in its type signature: a pass
//! that only reads names takes `&IdTable`, a pass that consumes
//! layout info takes `&SignatureTable`, and the lowering pass that
//! mutates both uses `&mut NamingCache`.
//!
//! - [`names`] — phase 1 output: top-level name → id maps. Filled
//!   by `pre_passes::preregister_ids`, grown by nested-function lowering,
//!   then frozen at the end of phase 1 (read-only after `freeze()`).
//! - [`signatures`] — phase 2 output: shape (field layout,
//!   method tables, class-vs-struct marker) keyed by `TypeId`.
//!   Filled by `pre_passes::preregister_signatures` /
//!   `pre_passes::lower_declarations`.
//! - [`NamingCache`] — façade combining both, threaded through
//!   `LowerCtx`. New code should consume the typed sub-tables
//!   directly.
//! - [`exports`] — what each crate of a workspace build publishes to its
//!   dependents, filled crate-by-crate as the workspace pipeline registers
//!   each crate's names. Empty and unconsulted on the single-crate path.

pub mod exports;
mod names;
mod signatures;

pub(crate) use names::{ConflictKind, IdTable, NameView};
pub(crate) use signatures::{
    resolve_user_type_in, FieldLayoutEntry, InheritanceClause, MethodEntry, NamingCache, Sight,
    SignatureTable,
};
