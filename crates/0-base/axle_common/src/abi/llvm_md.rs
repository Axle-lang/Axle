//! LLVM per-instruction metadata kind names + TBAA node strings.
//!
//! Sibling of [`crate::abi::loop_hints`]: the strings codegen passes to
//! `Context::get_kind_id` (and the node-label strings it bakes into the
//! metadata tuples) are an ABI contract with LLVM. A typo on either
//! side silently disables the metadata — LLVM does not recognise the
//! kind and drops it with no error, so the optimisation is lost (or an
//! orphan node is left behind). Centralising every kind name here keeps
//! the whole metadata-vs-LLVM surface auditable from one place, the same
//! discipline `loop_hints` already applies to the `!llvm.loop` property
//! names.

/// `!tbaa` — type-based alias analysis access tags on loads / stores.
pub const KIND_TBAA: &str = "tbaa";

/// `!range` — half-open value range `[lo, hi)` on integer loads.
pub const KIND_RANGE: &str = "range";

/// `!nonnull` — the loaded pointer is statically non-null.
pub const KIND_NONNULL: &str = "nonnull";

/// `!noundef` — the loaded scalar carries no `undef` / `poison` bit.
pub const KIND_NOUNDEF: &str = "noundef";

/// `!invariant.load` — the loaded location is immutable for the
/// program's lifetime, so LLVM may hoist / CSE the load.
pub const KIND_INVARIANT_LOAD: &str = "invariant.load";

/// `!invariant.group` — loads and stores naming one group read and write the
/// same location, so a load may be answered from the group's last store. The
/// claim is scoped to the group, not to the program's lifetime.
pub const KIND_INVARIANT_GROUP: &str = "invariant.group";

/// `!dereferenceable` — the loaded pointer addresses at least `N`
/// bytes that are always safe to read (`!{ i64 N }`), so LLVM may
/// hoist / speculate loads through it (LICM).
pub const KIND_DEREFERENCEABLE: &str = "dereferenceable";

/// `!align` — the pointer operand is aligned to at least N bytes.
pub const KIND_ALIGN: &str = "align";

/// `!prof` — static branch-weight profile on a conditional branch.
pub const KIND_PROF: &str = "prof";

/// Leading node-label string of a `!prof` branch-weights tuple
/// (`!{ !"branch_weights", i32 taken, i32 not_taken }`). LLVM matches
/// this exact label to recognise the tuple as branch weights.
pub const BRANCH_WEIGHTS: &str = "branch_weights";

/// `!unpredictable` — the branch or `select` it marks goes whichever way the
/// data decides, so no history helps; LLVM keeps a `select` a conditional move
/// instead of rebuilding a branch.
pub const KIND_UNPREDICTABLE: &str = "unpredictable";

/// Root node label of the flat per-primitive TBAA tree
/// (`!{ !"axle_root" }`).
pub const TBAA_ROOT: &str = "axle_root";

/// Per-primitive TBAA leaf labels — one alias class each. Every
/// pointer-shaped HIR type collapses onto [`TBAA_LEAF_PTR`]; anything
/// unclassified uses [`TBAA_LEAF_UNKNOWN`] (which opts out of TBAA).
pub const TBAA_LEAF_I8: &str = "axle_i8";
/// See [`TBAA_LEAF_I8`].
pub const TBAA_LEAF_I16: &str = "axle_i16";
/// See [`TBAA_LEAF_I8`].
pub const TBAA_LEAF_I32: &str = "axle_i32";
/// See [`TBAA_LEAF_I8`].
pub const TBAA_LEAF_I64: &str = "axle_i64";
/// See [`TBAA_LEAF_I8`].
pub const TBAA_LEAF_F32: &str = "axle_f32";
/// See [`TBAA_LEAF_I8`].
pub const TBAA_LEAF_F64: &str = "axle_f64";
/// See [`TBAA_LEAF_I8`].
pub const TBAA_LEAF_BOOL: &str = "axle_bool";
/// See [`TBAA_LEAF_I8`].
pub const TBAA_LEAF_CHAR: &str = "axle_char";
/// Collapsed leaf for every pointer-shaped HIR type.
pub const TBAA_LEAF_PTR: &str = "axle_ptr";
/// Fallback leaf for unclassified types — loads carrying it opt out of
/// TBAA entirely.
pub const TBAA_LEAF_UNKNOWN: &str = "axle_unknown";

/// Node-label prefix for a per-user-type struct-path TBAA descriptor
/// (`!{ !"axle_struct.<name>", leaf0, i64 off0, leaf1, i64 off1, … }`).
/// The `<name>` suffix (the module and the declared name) makes each user
/// type's descriptor a distinct metadata identity, so two structurally
/// identical structs never collapse and a field access on one is never
/// assumed to alias a field access on the other. A field access tag
/// `!{ struct_node, field_leaf, i64 offset }` names this node as its
/// base type, giving LLVM's struct-path alias analysis the containment
/// (`struct` aliases every field under it) and the field disjointness
/// (two fields at distinct offsets do not alias).
pub const TBAA_STRUCT_PREFIX: &str = "axle_struct";
