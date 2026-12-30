//! Layer: L0 — Vocabulary — what every phase names; depends on no tree.
//! Depends on: axle_common (L0), axle_interval (L0).
//!
//! The vocabulary of the HIR: what a program's nodes are *made of*, and what
//! they carry once sema has decided.
//!
//! Nothing here names an expression, a statement, a function or a program.
//! That is the membership rule, and the compiler holds it: `axle_hir`, which
//! owns the tree, depends on this crate and not the reverse. A method that
//! needs a node is written beside the node.
//!
//! # Module layout
//!
//! - [`ids`] — one newtype per domain ([`TypeId`], [`FunctionId`], [`LocalId`],
//!   [`HirNodeId`], …).
//! - [`positions`] — where a member stands in its declaration (a field, a variant, a
//!   trait method, a type parameter), apart from the slot it takes in memory.
//! - `ops` — the operator enums, one per family ([`ArithOp`], [`CmpOp`],
//!   [`LogicOp`], [`BitOp`], [`UnaryOp`], [`CastKind`]); `cast_between` picks
//!   the cast a pair of types converts through.
//! - [`ty`] — [`HirType`] and what is asked of a type alone: peeling,
//!   classification, layout, storage tier.
//! - [`verdict`] — the total enums a node carries for a decision sema makes and
//!   codegen transcribes, each with a documented conservative `Default`.
//! - `stamp` — [`Stamped`]: a fact with the pass and the rule that proved it.
//! - [`tables`] — static lookup tables: builtins, primitive methods, intrinsic
//!   lowerings, atomics, vector math.
//! - [`naming`] — name conventions shared across the sema / codegen boundary.

mod cast_between;
pub mod ids;
pub mod naming;
pub mod ops;
pub mod positions;
pub mod stamp;
pub mod tables;
pub mod ty;
pub mod vector;
pub mod verdict;
