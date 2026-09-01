//! `ClassFacts` — what a class *is*, carried on the class definition.
//!
//! # Pipeline role
//!
//! Everything here answers a question codegen asks while laying a class out or
//! allocating one of its instances: does the instance carry an RTTI header, must
//! a fresh one be zeroed, which destructor runs, which of `methods` is the
//! handle constructor, and which classes inherit from it. Each is decided by an
//! `axle_sema` pass and transcribed by codegen (CONV-001).
//!
//! # Why one grouped field and not six on the variant
//!
//! [`crate::HirTypeDef::Class`] is an enum variant, so every one of its fields
//! is written at every construction site. Six independent fields would be six
//! `Default`s spelled out at each of them, and — worse — six places for a
//! future fact to be added to five of. One named group is one line per site,
//! one `Default` to audit, and the natural home for the seventh fact.
//!
//! # Why fields and not the program-level sets they replace
//!
//! Membership sets keyed by [`crate::TypeId`] answer with silence. A class
//! absent from `tagless_classes` is tagged; a class absent from
//! `requires_zero_init` needs its `memset`. Both are correct defaults and both
//! are invisible: a dump shows nothing, and a reader cannot tell "the analysis
//! decided this" from "the analysis never ran". Worse, the two sets run in
//! opposite directions — one is a *negative* set (absence = keep the header),
//! the other a map whose *absent key* means `true` (absence = keep the memset)
//! — so reading them requires remembering which. The enums below say the answer
//! out loud, and their `Default` is that same silence made explicit.

use crate::ids::{FunctionId, TypeId};
use crate::verdict::{ClassOrigin, DtorOrigin, Finalization, RttiLayout, ZeroInitPolicy};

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
    /// Replaces membership in the program-wide *negative* `tagless_classes`
    /// set, and keeps its sense exactly: **absent from that set** meant "keep
    /// the header", and [`RttiLayout::default`] is [`RttiLayout::Tagged`],
    /// which also means "keep the header". A class nothing has analysed
    /// therefore still carries its tag, so an `is` check or a trait dispatch
    /// can never read a tag that was never stored.
    pub rtti: RttiLayout,

    /// Whether a fresh instance is `memset` to zero before its constructor
    /// runs.
    ///
    /// Replaces a lookup in the program-wide `requires_zero_init` map, whose
    /// **absent key meant `true`** — emit the memset. [`ZeroInitPolicy::default`]
    /// is [`ZeroInitPolicy::Required`], whose
    /// [`ZeroInitPolicy::emits_memset`] is likewise `true`, so an unanalysed
    /// class is still zeroed and no constructor can leave a field to be read,
    /// or torn down, as garbage.
    pub zero_init: ZeroInitPolicy,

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

    #[test]
    fn test_default_rtti_says_what_absence_from_tagless_classes_said() {
        // `tagless_classes` is a NEGATIVE set: a class absent from it keeps its
        // RTTI header. The pinned equivalence is that the default of the enum
        // replacing it keeps the header too — a double negative reported
        // backwards here would drop the tag slot from every unanalysed class
        // and make every `is` check read the first field as a type id.
        let absent_from_the_old_set_meant_keep_the_header = true;
        let keeps_header = matches!(ClassFacts::default().rtti, RttiLayout::Tagged);
        assert_eq!(keeps_header, absent_from_the_old_set_meant_keep_the_header);
    }

    #[test]
    fn test_default_zero_init_says_what_an_absent_requires_zero_init_key_said() {
        // `requires_zero_init` is a map whose ABSENT KEY meant `true` — emit the
        // pre-constructor memset. The pinned equivalence is that the default of
        // the enum replacing it emits the memset too; inverted, every class no
        // analysis reached would allocate uninitialised and its teardown would
        // walk garbage pointers.
        let absent_key_meant_emit_the_memset = true;
        assert_eq!(
            ClassFacts::default().zero_init.emits_memset(),
            absent_key_meant_emit_the_memset
        );
    }
}
