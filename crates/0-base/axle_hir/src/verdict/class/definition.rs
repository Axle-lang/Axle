//! What a class definition is, and how its instances are laid out.
//!
//! Destined for [`crate::HirTypeDef::Class`]; written by the `axle_sema` passes
//! that synthesise or measure classes, read by codegen's type declaration and
//! allocation lowering.

use serde::{Deserialize, Serialize};

use crate::ids::{FunctionId, TypeId};
use crate::ty::HirType;

/// Where a class comes from, and under which ABI contract its instances live.
///
/// The provenance decides two things at once — whether the instance is a
/// pointer or an integer handle, and whether this build may re-lay out the
/// fields — which is why they are one fact and not two membership sets.
///
/// # Which way "conservative" runs
///
/// [`ClassOrigin::User`] is the default: a class this build declared and may
/// lay out freely. It is the right answer for anything the front-end lowered
/// from source, and the wrong answer for a synthesised class — a stdlib class
/// mis-labelled `User` would be re-laid-out against the frozen offsets baked
/// into the embedded stdlib bitcode, so every field access across that boundary
/// reads the wrong slot. Only the synthesising pass writes the other variants,
/// at the point it creates the class.
// `HirType` carries `f32` / `f64` payloads and so is only `PartialEq`; the
// `TraitBox` variant inherits that.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub enum ClassOrigin {
    /// Declared in the program being compiled. Its layout is decided by this
    /// build, so a whole-program layout optimisation may apply to it.
    #[default]
    User,
    /// Synthesised from stdlib metadata as a **value** class: an ordinary heap
    /// struct whose layout is frozen by the stdlib build and must be reproduced
    /// byte for byte here.
    StdlibValue,
    /// Synthesised from stdlib metadata as a **handle** class: an instance is an
    /// integer (a widened box address), never a pointer, and the native side consumes the
    /// integer.
    ///
    /// Which native `__release` tears it down is **not** part of the
    /// provenance: that is the program-level
    /// [`crate::HirProgram::stdlib_handle_teardowns`] entry keyed by the same
    /// [`TypeId`], borrowable independently of the class facts.
    StdlibHandle,
    /// A coercion box wrapping a primitive so it can satisfy a trait
    /// (`trait_box_synth`). `trait_id` is the trait it stands for and `value_ty`
    /// the boxed primitive.
    TraitBox { trait_id: TypeId, value_ty: HirType },
}

impl ClassOrigin {
    /// Whether this build is free to change the class's field layout.
    ///
    /// False for every stdlib-synthesised origin: those offsets are baked into
    /// the embedded stdlib bitcode, and a layout that diverges from them makes
    /// the two units disagree about where a field lives.
    pub fn layout_is_mutable_here(&self) -> bool {
        match self {
            ClassOrigin::StdlibValue | ClassOrigin::StdlibHandle => false,
            ClassOrigin::User | ClassOrigin::TraitBox { .. } => true,
        }
    }

    /// Whether the class was **synthesised from precompiled stdlib metadata**
    /// rather than lowered from source in this compilation unit.
    ///
    /// Such a class arrives bodiless: the metadata carries its signatures, and
    /// its implementations live in `stdlib.bc`. Any check that reasons about a
    /// class's *bodies* — trait conformance, most obviously — has nothing to
    /// read and must exempt it, or it reports every method missing.
    ///
    /// The other synthesised origin is **not** in this set. A trait box is built
    /// here, with a body, and is answerable for it.
    ///
    /// Distinct from [`Self::layout_is_mutable_here`] on purpose, though the two
    /// agree today: one asks where the class came from, the other what this
    /// build may do to it, and a future origin could answer them differently.
    pub fn is_stdlib_synthesized(&self) -> bool {
        match self {
            ClassOrigin::StdlibValue | ClassOrigin::StdlibHandle => true,
            ClassOrigin::User | ClassOrigin::TraitBox { .. } => false,
        }
    }
}

/// Whether an instance carries the RTTI header slot.
///
/// # Which way "conservative" runs
///
/// [`RttiLayout::Tagged`] keeps the header. It protects against an `is` check
/// or a trait dispatch reading a tag that was never stored, and it costs one
/// slot per instance plus the store that fills it. Dropping the header from a
/// class something does observe through its tag reads whatever the first field
/// happens to be as a type id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum RttiLayout {
    /// The leading `{ i32 __type_id }` header is present and written at
    /// construction. The default, and what an un-run analysis leaves behind.
    #[default]
    Tagged,
    /// The class is proven monomorphic — no base, no subclass, no trait, never
    /// the receiver of an `is` check or a trait dispatch — so nothing can read
    /// its tag. The header slot and its store are both dropped.
    Tagless,
}

/// Where a class's destructor comes from.
///
/// The distinction is load-bearing beyond bookkeeping: only a synthesised
/// destructor is elidable by the owned-graph stack promotion, because it does
/// nothing but release what the promotion has already reclaimed. A user-written
/// `drop()` may do anything and is never elided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum DtorOrigin {
    /// The class has no destructor. The default.
    #[default]
    None,
    /// A `drop()` the user wrote. Its body is arbitrary, so it always runs.
    UserWritten(FunctionId),
    /// A destructor synthesised from the class's owned fields, and therefore
    /// elidable when the promotion has already reclaimed every one of them.
    Synthesised(FunctionId),
}

impl DtorOrigin {
    /// The destructor's [`FunctionId`], whatever its origin.
    pub fn function(self) -> Option<FunctionId> {
        match self {
            DtorOrigin::None => None,
            DtorOrigin::UserWritten(f) | DtorOrigin::Synthesised(f) => Some(f),
        }
    }

    /// Whether the owned-graph stack promotion may drop this destructor call.
    ///
    /// Answers about **this class's own** destructor and nothing else. A
    /// subclass whose own destructor is synthesised may still reach a
    /// user-written `drop()` through its base chain, and this returns `true`
    /// for it — which is correct for the promotion (it elides a container's
    /// call only when it has reclaimed every child, and the chain tail is a
    /// separate call) and **wrong** for any reader asking "does tearing this
    /// down run user code". That reader wants [`Finalization`].
    pub fn is_elidable(self) -> bool {
        matches!(self, DtorOrigin::None | DtorOrigin::Synthesised(_))
    }
}

/// What tearing an instance down actually *does* — **chain included**.
///
/// # Why this is not [`DtorOrigin`]
///
/// `DtorOrigin` is about one function: who wrote this class's destructor. This
/// is about one teardown: what running it, and everything it chains to, costs.
/// The two answer differently for exactly the shape inheritance produces —
/// `class B : A` where `B` owns a field and `A` wrote a `drop()`. `B`'s own
/// destructor is synthesised, so `DtorOrigin::Synthesised`; but its tail
/// invokes `A::__dtor`, so the teardown runs user code and [`Self::Trivial`] /
/// [`Self::FieldRelease`] would both be lies about it.
///
/// # Which way each answer is wrong
///
/// The reader is a tier decision — an allocator that reclaims in bulk cannot
/// run per-object code, so it needs to know whether there *is* any. Reporting
/// [`Self::UserEffecting`] for a teardown that is in fact inert costs a tier: a
/// class that could have lived in an arena lives on the heap. Reporting
/// [`Self::FieldRelease`] for a teardown that closes a socket **skips the
/// close**, silently, at the moment the chunk is recycled.
///
/// # Where the conservatism lives, and why not in the default
///
/// The default is [`Self::Trivial`], mirroring [`DtorOrigin::None`] — the two
/// are derived from each other in the same pass, and a default that disagreed
/// with its own source would be a third answer nobody wrote. It is also nearly
/// unobservable: the stamp walks **every** facts-carrying class, so a class
/// that reaches a tier decision has had its verdict computed, not defaulted.
///
/// The conservatism sits one level out, on the **lookup**: a type with no facts
/// slot at all — an `exception` is a separate circuit and has none — has no
/// entry to read, and the reader answers [`Self::UserEffecting`] for it. That
/// is the silence worth being afraid of, and it is a different silence from
/// "this class was classified and the answer is nothing to run".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Finalization {
    /// No destructor anywhere in the chain. Nothing runs at teardown.
    #[default]
    Trivial,
    /// Every destructor in the chain is compiler-synthesised: each releases
    /// its own class's owned fields and does nothing else, so the teardown has
    /// no effect a caller can observe beyond the deallocations it performs.
    FieldRelease,
    /// A user-written `drop()` is reachable through the chain. Its body is
    /// arbitrary — it may close a handle, unlock a mutex, or write to a log —
    /// so the teardown has to run, wherever the instance lives.
    UserEffecting,
}

impl Finalization {
    /// Whether tearing an instance down runs code a caller could observe.
    ///
    /// The question a bulk-reclaiming tier asks. `false` does **not** mean
    /// "nothing to do": a [`Self::FieldRelease`] teardown still owes the
    /// deallocation of whatever its fields point at, which is a separate
    /// question answered per field.
    pub fn runs_user_code(self) -> bool {
        matches!(self, Finalization::UserEffecting)
    }

    /// The weaker of two verdicts — the one that promises less.
    ///
    /// Used to fold a base chain: a class is only as inert as the least inert
    /// destructor it reaches, so `join` is what makes the chain walk a fold
    /// rather than a special case at each level.
    pub fn join(self, other: Finalization) -> Finalization {
        match (self, other) {
            (Finalization::UserEffecting, _) | (_, Finalization::UserEffecting) => {
                Finalization::UserEffecting
            }
            (Finalization::FieldRelease, _) | (_, Finalization::FieldRelease) => {
                Finalization::FieldRelease
            }
            (Finalization::Trivial, Finalization::Trivial) => Finalization::Trivial,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_class_origin_default_is_a_user_class_with_a_mutable_layout() {
        let o = ClassOrigin::default();
        assert_eq!(o, ClassOrigin::User);
        assert!(o.layout_is_mutable_here());
    }

    #[test]
    fn test_class_origin_stdlib_variants_freeze_the_layout() {
        // The failure this blocks: re-laying out a class whose offsets are baked
        // into the embedded stdlib bitcode, so both units disagree on a field.
        assert!(!ClassOrigin::StdlibValue.layout_is_mutable_here());
        assert!(!ClassOrigin::StdlibHandle.layout_is_mutable_here());
    }

    #[test]
    fn test_rtti_layout_default_keeps_the_header() {
        assert_eq!(RttiLayout::default(), RttiLayout::Tagged);
    }

    #[test]
    fn test_dtor_origin_default_is_no_destructor() {
        assert_eq!(DtorOrigin::default(), DtorOrigin::None);
        assert_eq!(DtorOrigin::default().function(), None);
    }

    #[test]
    fn test_dtor_origin_user_written_is_never_elidable() {
        let f = FunctionId::new(7);
        assert!(!DtorOrigin::UserWritten(f).is_elidable());
        assert!(DtorOrigin::Synthesised(f).is_elidable());
        assert_eq!(DtorOrigin::UserWritten(f).function(), Some(f));
    }

    #[test]
    fn test_class_facts_round_trip_through_bincode() {
        let cfg = bincode::config::standard();
        let origin = ClassOrigin::TraitBox {
            trait_id: TypeId::new(2),
            value_ty: HirType::I32,
        };
        let bytes = bincode::serde::encode_to_vec(&origin, cfg).expect("encode");
        let (back, _): (ClassOrigin, usize) =
            bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");
        assert_eq!(back, origin);

        for r in [RttiLayout::Tagged, RttiLayout::Tagless] {
            let bytes = bincode::serde::encode_to_vec(r, cfg).expect("encode");
            let (back, _): (RttiLayout, usize) =
                bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");
            assert_eq!(back, r);
        }
    }
}
