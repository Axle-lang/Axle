//! `ClassFacts` — what a class *is*, carried on the class definition.
//!
//! # Pipeline role
//!
//! Everything here answers a question codegen asks while laying a class out or
//! allocating one of its instances: does the instance carry an RTTI header,
//! which destructor runs, which of `methods` is the handle constructor, and
//! which classes inherit from it. Each is decided by an `axle_sema` pass and
//! transcribed by codegen (CONV-001).
//!
//! # Why one grouped field and not six on the variant
//!
//! [`crate::program::HirTypeDef::Class`] is an enum variant, so every one of its fields
//! is written at every construction site. Six independent fields would be six
//! `Default`s spelled out at each of them, and — worse — six places for a
//! future fact to be added to five of. One named group is one line per site,
//! one `Default` to audit, and the natural home for the next fact.
//!
//! # Why fields, and when a program-level table is right instead
//!
//! A set keyed by [`axle_hir_core::ids::TypeId`] answers with silence, and silence is
//! invisible: a dump shows nothing, and a reader cannot tell "the analysis
//! decided this" from "the analysis never ran". Worse, several can run in
//! opposite directions — `thread_local_shared_classes` is a positive set where
//! absence means *no*, [`crate::program::HirProgram::requires_zero_init`] a map whose
//! *absent key* means `true` — so reading them requires remembering which. The
//! enums below say the answer out loud, and their `Default` is that same
//! silence made explicit.
//!
//! The line is the **domain**, not taste. A fact about *this* class — its
//! header, its destructor, its descendants — has one answer per definition and
//! belongs here. A fact about an aggregate the allocator is handed is asked of
//! structs, exceptions and aliases too, which carry no [`ClassFacts`]; it stays
//! a program-level table, and codegen reads it there.

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::verdict::{ClassOrigin, ClassSharing, DtorOrigin, Finalization, RttiLayout};

/// The sema-decided facts a class definition carries.
///
/// Every field defaults to the conservative answer of the analysis that writes
/// it, so a class built before any analysis ran — a test fixture, a class
/// registered during lowering — behaves exactly as it did when these facts
/// lived in program-level sets nobody had filled.
#[derive(Debug, Clone, Default)]
pub struct ClassFacts {
    /// Where the class comes from, and therefore whether this build may lay it
    /// out — see [`ClassOrigin`]. Defaults to [`ClassOrigin::User`], the shape
    /// of a class the front-end lowered from source; the synthesising passes
    /// write the other variants at the moment they create the class.
    pub origin: ClassOrigin,

    /// Whether instances carry the leading `{ i32 __type_id }` RTTI header.
    ///
    /// [`RttiLayout::default`] is [`RttiLayout::Tagged`] — keep the header — so
    /// a class nothing has analysed still carries its tag, and an `is` check or
    /// a trait dispatch can never read a tag that was never stored. Inverted,
    /// every unanalysed class would lose the slot and every such check would
    /// read its first field as a type id.
    pub rtti: RttiLayout,

    /// Where the class's destructor comes from, and therefore whether the
    /// owned-graph stack promotion may elide the call — see [`DtorOrigin`].
    /// Defaults to [`DtorOrigin::None`]: a class nothing registered a
    /// destructor for has none to run.
    pub dtor: DtorOrigin,

    /// What tearing an instance down *does*, base chain included — see
    /// [`Finalization`]. The question a bulk-reclaiming tier asks, and a
    /// different one from [`Self::dtor`]: that field is about one function,
    /// this one about one teardown.
    ///
    /// Defaults to [`Finalization::Trivial`], mirroring [`DtorOrigin::None`]
    /// beside it: the two are written by one pass from one another, and a
    /// default that disagreed with its own source would be a third answer
    /// nobody wrote. Unlike the fields above, this default is not where the
    /// conservatism lives — the stamp reaches every facts-carrying class, so
    /// the value a tier decision reads is computed rather than defaulted, and
    /// a type with **no facts slot** is the silence that answers
    /// [`Finalization::UserEffecting`] at the lookup instead.
    pub finalization: Finalization,

    /// Every class whose `base` chain reaches this one, transitively.
    ///
    /// Empty by default, which is the conservative direction for its reader: an
    /// `x is T` check over an empty descendant list accepts only `T` itself, so
    /// a missing entry rejects a subclass that should have matched — a wrong
    /// `false`, never a wrong `true` that would let an unrelated instance
    /// through the check and be read at the wrong layout.
    pub descendants: Vec<TypeId>,

    /// The constructor of a stdlib **handle** class, when this is one.
    ///
    /// Written by the pass that synthesises the constructor, at the moment it
    /// pushes the [`FunctionId`] into the class's `methods` — the only place
    /// that knows, by construction, which entry is the constructor rather than
    /// a method whose name happens to end the same way.
    ///
    /// `None` for every non-handle class, and for a handle class whose
    /// constructor has not been registered yet. A consumer that finds `None`
    /// where it needs a constructor raises a typed internal error rather than
    /// guessing, which is the difference between a diagnostic and a call into
    /// the wrong FFI shim.
    pub handle_ctor: Option<FunctionId>,

    /// Whether an instance may be held by several owning places — see
    /// [`ClassSharing`]. Written by the `object_sharing` analysis through
    /// [`Self::set_sharing`] and by nothing else.
    ///
    /// Defaults to [`ClassSharing::Sole`]: a class nothing analysed keeps
    /// today's one-owner release. The reader is scheduled after the writer, so
    /// the default is only observable in a fixture.
    pub sharing: ClassSharing,
}

impl ClassFacts {
    /// Stamp [`Self::dtor`].
    pub fn set_dtor(&mut self, origin: DtorOrigin) {
        self.dtor = origin;
    }

    /// Stamp [`Self::finalization`].
    pub fn set_finalization(&mut self, verdict: Finalization) {
        self.finalization = verdict;
    }

    /// Stamp [`Self::sharing`] — the fact's one write door (CONV-040).
    pub fn set_sharing(&mut self, sharing: ClassSharing) {
        self.sharing = sharing;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_class_facts_default_is_a_plain_user_class() {
        let f = ClassFacts::default();
        assert_eq!(f.origin, ClassOrigin::User);
        assert_eq!(f.dtor, DtorOrigin::None);
        assert!(f.descendants.is_empty());
        assert_eq!(f.handle_ctor, None);
        assert_eq!(f.sharing, ClassSharing::Sole);
    }

    #[test]
    fn test_set_sharing_is_the_door_that_stamps_the_verdict() {
        let mut f = ClassFacts::default();
        f.set_sharing(ClassSharing::Counted);
        assert_eq!(f.sharing, ClassSharing::Counted);
    }

    /// The two destructor facts default to the same answer.
    ///
    /// One pass writes both, deriving one from the other, so a default that
    /// disagreed with its own source would be a third verdict nobody wrote:
    /// `dtor` saying "no destructor" while `finalization` said "runs user
    /// code". The conservatism for this pair is not here — it is on the
    /// *lookup*, for a type carrying no facts at all — and pinning the
    /// agreement is what keeps that split deliberate rather than accidental.
    #[test]
    fn test_the_two_destructor_facts_default_to_the_same_answer() {
        let f = ClassFacts::default();
        assert_eq!(f.dtor, DtorOrigin::None);
        assert_eq!(f.finalization, Finalization::Trivial);
        assert!(
            !f.finalization.runs_user_code(),
            "a default that ran user code would contradict `DtorOrigin::None` \
             beside it"
        );
        assert!(f.dtor.is_elidable());
    }

    /// The unanalysed class keeps its tag. Reported backwards, every class no
    /// analysis reached loses the slot and every `is` check against one reads
    /// its first field as a type id.
    #[test]
    fn test_default_rtti_keeps_the_header() {
        assert_eq!(ClassFacts::default().rtti, RttiLayout::Tagged);
    }
}
