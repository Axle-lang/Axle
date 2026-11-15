//! The per-slot release a dynamic array owes its elements, and the evidence
//! [`ArrayElementCleanup::classify`] requires before it will name one.
//!
//! Entry: an element type, a destructor registry, and the caller's statement of
//! what this array's slots are *its own* to release. Exit: one cleanup verdict.
//! Nothing here reads or writes a program — it is the single door every
//! per-slot release goes through, which is what makes the evidence a
//! precondition rather than a convention.
//!
//! # Why a release needs evidence and a decrement does not
//!
//! The verdicts are not equally dangerous. [`ArrayElementCleanup::RefcountDec`]
//! and [`ArrayElementCleanup::WeakDec`] balance a count the store itself
//! incremented, so running one on a slot two arrays share is arithmetic, not a
//! free. [`ArrayElementCleanup::FreeString`],
//! [`ArrayElementCleanup::DtorThenFree`] and
//! [`ArrayElementCleanup::TraitObject`] **release storage**: run one on a slot
//! another owner still holds and the second release is a double free — a crash
//! in a program with no `unsafe` in it. So exactly those arms are gated, and
//! the gate is a parameter the caller cannot omit.
//!
//! # Which way conservative runs
//!
//! Towards **leaking**. Withheld evidence costs the elements their release: the
//! buffer is freed and the payloads are abandoned, which is memory-safe and
//! visible only as RSS. The failure the gate is protecting against is the other
//! one, and it is not recoverable. A caller that cannot prove sole ownership
//! must say [`SlotOwnership::Borrowed`] and take the leak.

use crate::ids::TypeId;
use crate::ty::{ElementClassFacts, HirType};
use crate::RefcountAtomicity;

/// Per-element cleanup discriminator for [`super::HirStmtKind::FreeArray`].
///
/// Sema's cleanup classifier picks one variant per `T[]` binding at
/// scope exit based on the element type. Codegen consumes the
/// discriminator in `alloc::array_free::lower_free_array` to emit
/// the matching per-slot LLVM IR.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ArrayElementCleanup {
    /// POD element type — slot release is a no-op, only the array
    /// buffer is freed.
    None,
    /// `Shared<U>` element — `axle_refcount_decrement(slot)` runs on
    /// every non-null slot; on the `== 1` (last-strong) branch codegen
    /// calls U's destructor (when `Some` — the class has one registered)
    /// before `axle_shared_free(slot)`. The runtime's `axle_shared_free`
    /// only releases storage; the user destructor is the compiler's
    /// responsibility, so the class id rides here for codegen to look up.
    /// `None` for a `Shared<U>` whose `U` has no destructor (POD payload).
    ///
    /// The second field is the atomic-vs-plain decrement shape — see
    /// [`crate::HirExprKind::RefcountInc`]'s `atomicity` contract. Defaults
    /// to [`crate::RefcountAtomicity::Atomic`]; `hir_analyses::thread_locality`
    /// stamps [`crate::RefcountAtomicity::Plain`] in place.
    RefcountDec(Option<TypeId>, crate::RefcountAtomicity),
    /// A heap class slot — the class destructor, when it owns one, then
    /// `libc::free(slot)`. A class with no destructor still owns its allocation.
    DtorThenFree(TypeId),
    /// Owned `string` element — `axle_string_free(slot)` runs on every non-null
    /// slot before the buffer is freed (bare type, no class id — CONV-016; safe
    /// on a literal's static tag and on a zeroed unwritten slot). Stamped only
    /// where every slot is proven the array's own: a collection's backing
    /// element-owning `string[]` field, a local `string[]` whose every store is
    /// a fresh owner (`ffi_string_ownership`'s array pass), and the `string[]`
    /// an awaited join mints. Never a `string[]` whose elements may alias or be
    /// borrowed.
    FreeString,
    /// `Weak<U>` element — a **non-owning** weak reference. Codegen emits the
    /// null-safe `axle_weak_decrement(slot)` on every non-null slot, never a
    /// strong release: freeing here would double-free the payload a live strong
    /// owner still holds. No class id / atomicity (mirror of the scalar-field
    /// [`crate::HirExprKind::WeakDec`]).
    WeakDec,
    /// A `dyn Trait` element — the slot holds a class or a value box whose
    /// concrete destructor is selected at run time from the object's
    /// `__type_id`. Codegen emits the same tag dispatch a trait-typed owned
    /// binding takes: the implementer's destructor (when it has one) then the
    /// release of the object. Carries the trait whose implementer closure is
    /// the tag set.
    TraitObject(TypeId),
    /// A `struct` element whose fields hold storage. The value is laid out in
    /// the buffer itself, so there is no pointer to load and no slot to skip:
    /// the struct's destructor runs over each slot's **address**, and nothing
    /// is freed per slot. An unwritten slot is zeroed, and a destructor
    /// releases a null field as nothing.
    ///
    /// Named only for an array proven the one route to what its slots hold:
    /// two slots holding one struct's handles would release each buffer
    /// twice.
    ValueDtor(TypeId),
}

/// Whether an array's slots of one element kind are the array's own to
/// release, or somebody else's to keep.
///
/// A two-variant enum rather than a bare positional `bool` (CONV-015): the
/// call site reads [`SlotOwnership::Borrowed`], not `false`, and the two
/// spellings of the answer cannot be swapped by accident.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SlotOwnership {
    /// The array is the only owner of these slots — release each live one at
    /// teardown.
    Owned,
    /// Somebody else owns them. Leave them alone; the array frees its buffer
    /// and abandons the payloads.
    #[default]
    Borrowed,
}

/// The evidence [`ArrayElementCleanup::classify`] requires, one answer per
/// element kind whose release could double-free.
///
/// The two travel together through every caller, so they are a named struct
/// rather than two positionals of one type — which is also the shape that
/// makes a swap impossible to write (CONV-014).
///
/// The two questions have **different evidence** and must not be collapsed
/// into one flag. A collection's backing `string[]` field is stamped
/// element-owning at generic instantiation; a local `T[]` of an owned class is
/// proven element-owning by walking the function that declares it. A caller
/// holding one proof and not the other says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ElementOwnership {
    /// Whether this array's `string` slots are its own to `axle_string_free`.
    pub strings: SlotOwnership,
    /// Whether this array's owned-class slots are its own to destruct and
    /// free.
    pub objects: SlotOwnership,
}

impl ElementOwnership {
    /// Neither kind is proven — the array releases its buffer and nothing
    /// else. The answer a caller gives when it has no proof to offer, and the
    /// [`Default`].
    pub fn borrowed() -> Self {
        Self::default()
    }

    /// The array solely owns its owned-class slots; its `string` slots are
    /// still somebody else's.
    ///
    /// The asymmetry is not an oversight. A container's `string[]` earns its
    /// element walk from a stamp `hir_builder` writes at instantiation, and no
    /// caller of this constructor holds that stamp; every one of them is
    /// instead speaking for an aggregate that owns its objects outright — a
    /// class field released by that class's destructor, an enum payload
    /// released with its variant, or the zeroing decision, which must assume
    /// the widest walk any later caller could ask for.
    pub fn owns_objects() -> Self {
        Self {
            strings: SlotOwnership::Borrowed,
            objects: SlotOwnership::Owned,
        }
    }
}

/// `true` when the element is an owned heap instance, `HeapOwned<User(class)>`
/// — possibly under a nullable layer. A struct, an enum and a handle stay bare.
fn wraps_owned_class(elem: &HirType) -> bool {
    match elem {
        HirType::HeapOwned(inner) => inner.peel_class_id().is_some(),
        HirType::Nullable(inner) => wraps_owned_class(inner),
        HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::String
        | HirType::ArenaRef(..)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::Ptr(_)
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Future(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::User(_)
        | HirType::TraitObject { .. }
        | HirType::TypeParam(_)
        | HirType::Error => false,
    }
}

impl ArrayElementCleanup {
    /// `true` when running this arm over a slot whose element was **moved into
    /// another buffer** would release it a second time.
    ///
    /// [`Self::FreeString`], [`Self::DtorThenFree`] and [`Self::TraitObject`]
    /// release storage, so the new buffer and the old one would both free it.
    /// [`Self::WeakDec`] joins them because a move has no matching increment —
    /// the HIR has no `WeakInc` — while [`Self::RefcountDec`] does not: the
    /// move store raises the strong count the decrement balances.
    pub fn releases_a_moved_element(&self) -> bool {
        matches!(
            self,
            Self::FreeString
                | Self::DtorThenFree(_)
                | Self::TraitObject(_)
                | Self::WeakDec
                | Self::ValueDtor(_)
        )
    }

    /// Pick the per-slot cleanup for a dynamic-array element of type `elem`.
    ///
    /// Order matters (see the inline comments): `Shared<U>` and then `Weak<U>`
    /// both match before the plain-class dtor lookup, so a class is routed by
    /// its ownership wrapper — refcount, weak-only, or [`Self::DtorThenFree`] —
    /// and never dropped twice.
    ///
    /// The one classifier shared by `hir_passes::drop_insertion` (a
    /// local `T[]`'s scope-exit cleanup), `hir_builder::synth_dtor`
    /// (an owned `T[]` field's destructor cleanup) and
    /// `hir_analyses::alloc_routing` (whether a `new T[n]` buffer must be
    /// zeroed for that walk).
    ///
    /// `owns` is the evidence, and it gates the two arms that **release
    /// storage** — [`Self::FreeString`] and [`Self::DtorThenFree`]. Without it
    /// neither can be named, whatever the element type says: an element type
    /// states what a slot *is*, never who is entitled to free it, and the whole
    /// family of double frees this gate exists to prevent came from reading the
    /// first as an answer to the second. [`Self::RefcountDec`] and
    /// [`Self::WeakDec`] are ungated — each balances a count the store
    /// incremented, so a second decrement on a shared slot is arithmetic rather
    /// than a release.
    ///
    /// `has_dtor(class)` reports whether a user class owns a destructor
    /// (explicit or synthesised). A heap class **without** one still owns its
    /// allocation: the `HeapOwned<User(class)>` spelling states that about the
    /// type, and a bare `User(class)` needs [`Self::classify_with_facts`] to
    /// tell a class from a struct or a handle.
    pub fn classify(
        elem: &HirType,
        has_dtor: impl Fn(TypeId) -> bool,
        owns: ElementOwnership,
    ) -> Self {
        Self::classify_with(elem, has_dtor, |_| false, owns)
    }

    /// The verdict for a slot holding a struct value, `None` when `elem` is
    /// anything else.
    ///
    /// A struct whose fields hold storage runs its destructor on the slot's
    /// address, under the same evidence an owned class needs. A nullable
    /// struct slot is declined: its layout carries a presence tag the walk
    /// does not read, so its storage is left unreleased rather than torn down
    /// through a slot that may hold nothing.
    fn of_struct_slot<D, T, H, V>(
        elem: &HirType,
        facts: &ElementClassFacts<D, T, H, V>,
        owns: ElementOwnership,
    ) -> Option<Self>
    where
        D: Fn(TypeId) -> bool,
        T: Fn(TypeId) -> bool,
        H: Fn(TypeId) -> bool,
        V: Fn(TypeId) -> bool,
    {
        let HirType::User(id) = elem.peel_nullable() else {
            return None;
        };
        let answers = facts.answers(*id);
        if !answers.is_struct_value {
            return None;
        }
        let held_bare = !matches!(elem, HirType::Nullable(_));
        let owned = matches!(owns.objects, SlotOwnership::Owned);
        Some(if held_bare && owned && answers.has_dtor {
            Self::ValueDtor(*id)
        } else {
            Self::None
        })
    }

    /// [`Self::classify`] for a caller that can also tell a trait from a
    /// concrete class.
    ///
    /// The trait answer needs the program's type table, which
    /// [`Self::classify`] deliberately does not carry: a `dyn Trait` slot
    /// releases its element through a run-time dispatch, so naming that cleanup
    /// without knowing the id is a trait would hand the release a
    /// concrete-class teardown. A caller that cannot answer passes `|_| false`
    /// and leaves a bare `User(class)` alone; a `HeapOwned<User(class)>`
    /// wrapper still states ownership.
    pub fn classify_with(
        elem: &HirType,
        has_dtor: impl Fn(TypeId) -> bool,
        is_trait: impl Fn(TypeId) -> bool,
        owns: ElementOwnership,
    ) -> Self {
        Self::classify_with_facts(
            elem,
            ElementClassFacts {
                has_dtor,
                is_trait,
                is_heap_class: |_| false,
                is_struct_value: |_| false,
            },
            owns,
        )
    }

    /// The full classifier, for a caller that also knows which ids name a
    /// **heap** class. A class without a `drop()` still owns its allocation;
    /// `is_heap_class` separates it from an inline struct/enum and a handle.
    pub fn classify_with_facts<D, T, H, V>(
        elem: &HirType,
        facts: ElementClassFacts<D, T, H, V>,
        owns: ElementOwnership,
    ) -> Self
    where
        D: Fn(TypeId) -> bool,
        T: Fn(TypeId) -> bool,
        H: Fn(TypeId) -> bool,
        V: Fn(TypeId) -> bool,
    {
        if matches!(elem, HirType::HeapShared(_)) {
            // Carry the inner class id only when it owns a destructor, so
            // codegen runs it before `axle_shared_free` on the last drop.
            let class = elem.peel_class_id().filter(|&c| facts.answers(c).has_dtor);
            return Self::RefcountDec(class, RefcountAtomicity::default());
        }

        // A `Weak<U>` element releases only its weak count. MUST precede the
        // `peel_class_id` lookup below: `peel_class_id` traverses `HeapWeak`
        // down to `U`, so a `Weak<UserClass>` whose `U` owns a `drop()` would
        // otherwise misclassify as `DtorThenFree` and double-free `U`.
        if matches!(elem, HirType::HeapWeak(_)) {
            return Self::WeakDec;
        }

        // A struct is laid out in the slot. MUST precede the class arm below:
        // `peel_class_id` reads a struct id as a class, and `DtorThenFree`
        // would load the slot's first word as an object pointer.
        if let Some(verdict) = Self::of_struct_slot(elem, &facts, owns) {
            return verdict;
        }

        // An owned class: runs `__dtor` (when registered) + `libc::free` on
        // every live slot, emitted only against proof no other owner holds them
        // (`peel_class_id` can't tell the two apart from the element type
        // alone).
        if matches!(owns.objects, SlotOwnership::Owned) {
            if let Some(class) = elem.peel_class_id() {
                let answers = facts.answers(class);
                if answers.has_dtor {
                    return Self::DtorThenFree(class);
                }
                if answers.is_trait {
                    return Self::TraitObject(class);
                }

                // The wrapper a class *instance* carries states that the slot
                // owns a heap allocation, even with no registered `drop()`.
                if answers.is_heap_class || wraps_owned_class(elem) {
                    return Self::DtorThenFree(class);
                }
            }
        }
        if matches!(elem, HirType::String) && matches!(owns.strings, SlotOwnership::Owned) {
            return Self::FreeString;
        }

        // Exhaustive (CONV-003): a new owning type answered `None` here would
        // go unreleased, and one wrongly answered a release would tear down
        // bytes nothing zeroed.
        // Its twin `slot_ownership::classify` breaks on a new `HirType` too.
        match elem {
            // Returned above whatever the evidence says.
            HirType::HeapShared(_) | HirType::HeapWeak(_) => Self::None,

            // Owns storage, but an arm above declined — no destructor on the
            // class, or the caller withheld the evidence. Declining leaks;
            // naming a release without the proof double-frees.
            HirType::String
            | HirType::HeapOwned(_)
            | HirType::Nullable(_)
            | HirType::Borrow(_)
            | HirType::User(_)
            | HirType::TraitObject { .. } => Self::None,

            // Storage somebody else releases: the arena by resetting, and
            // whoever made what the raw pointer names.
            HirType::ArenaRef(..) | HirType::Ptr(_) => Self::None,

            // Stored inline, so the buffer's own free releases them. A `T[][]`
            // is not one of these — it is a `HeapOwned` of a buffer, above.
            HirType::Array { .. } | HirType::Vec { .. } | HirType::Tuple(_) => Self::None,

            // A handle whose storage the runtime owns — the coroutine frame
            // behind a `Future`, a function's code, a range's bounds.
            HirType::Future(_) | HirType::Function(_) | HirType::Range(_) => Self::None,

            // Scalars, and the two types no slot holds a live value of.
            HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::U8
            | HirType::U16
            | HirType::U32
            | HirType::U64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
            | HirType::Unit
            | HirType::TypeParam(_)
            | HirType::Error => Self::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::ty::ElementClassFacts;

    use super::*;

    // ── ArrayElementCleanup::classify ───────────────────────────────
    //
    // The classifier picks the per-slot cleanup of a `T[]` at scope
    // exit. A wrong variant is a double-free (Shared + dtor fired
    // twice) or a leak (dtor never fired), so each branch is locked.

    #[test]
    fn test_classify_shared_with_dtor_carries_class_for_refcount() {
        let class = TypeId::new(7);
        let elem = HirType::HeapShared(Box::new(HirType::User(class)));
        // The inner class has a destructor, so its id rides the refcount path and
        // codegen fires the dtor before `shared_free`. The object evidence is
        // granted deliberately: withheld, the owned-class arm is off anyway and the
        // arm-ordering claim below would hold for the wrong reason.
        let got =
            ArrayElementCleanup::classify(&elem, |c| c == class, ElementOwnership::owns_objects());
        assert_eq!(
            got,
            ArrayElementCleanup::RefcountDec(Some(class), RefcountAtomicity::default())
        );
    }

    #[test]
    fn test_classify_shared_pod_payload_refcount_without_class() {
        let class = TypeId::new(7);
        let elem = HirType::HeapShared(Box::new(HirType::User(class)));
        // No destructor on the inner class → refcount path with no id.
        let got = ArrayElementCleanup::classify(&elem, |_| false, ElementOwnership::borrowed());
        assert_eq!(
            got,
            ArrayElementCleanup::RefcountDec(None, RefcountAtomicity::default())
        );
    }

    #[test]
    fn test_classify_bare_class_with_dtor_and_evidence_uses_dtor_then_free() {
        let class = TypeId::new(3);
        let elem = HirType::User(class);
        let got =
            ArrayElementCleanup::classify(&elem, |c| c == class, ElementOwnership::owns_objects());
        assert_eq!(got, ArrayElementCleanup::DtorThenFree(class));
    }

    #[test]
    fn test_classify_pod_element_is_none() {
        let got = ArrayElementCleanup::classify(
            &HirType::I32,
            |_| true,
            ElementOwnership {
                strings: SlotOwnership::Owned,
                objects: SlotOwnership::Owned,
            },
        );
        assert_eq!(got, ArrayElementCleanup::None);
    }

    /// The wrapper `HeapOwned<User(class)>` alone says the slot owns a heap
    /// allocation, so a caller without the type table still frees it.
    #[test]
    fn test_classify_heap_owned_class_without_dtor_frees_the_slot() {
        let class = TypeId::new(3);
        let heap = HirType::HeapOwned(Box::new(HirType::User(class)));
        let nullable = HirType::Nullable(Box::new(heap.clone()));
        for elem in [heap, nullable] {
            assert_eq!(
                ArrayElementCleanup::classify(&elem, |_| false, ElementOwnership::owns_objects()),
                ArrayElementCleanup::DtorThenFree(class),
                "{elem:?} owns a heap instance"
            );
        }
        // The wrapper around a non-class pointee owns no class instance.
        assert_eq!(
            ArrayElementCleanup::classify(
                &HirType::HeapOwned(Box::new(HirType::I32)),
                |_| false,
                ElementOwnership::owns_objects()
            ),
            ArrayElementCleanup::None
        );
    }

    #[test]
    fn test_classify_bare_class_without_dtor_is_none() {
        let class = TypeId::new(3);
        let elem = HirType::User(class);
        // A plain class with no destructor needs no slot cleanup — and the
        // evidence is granted, so the `None` comes from the missing destructor
        // and not from a withheld proof.
        let got = ArrayElementCleanup::classify(&elem, |_| false, ElementOwnership::owns_objects());
        assert_eq!(got, ArrayElementCleanup::None);
    }

    /// A heap class with no `drop()` still owns the allocation `new` made, so
    /// the slot's teardown frees it even though there is no destructor to run.
    #[test]
    fn test_classify_heap_class_without_dtor_frees_the_slot() {
        let class = TypeId::new(3);
        let elem = HirType::HeapOwned(Box::new(HirType::User(class)));
        let got = ArrayElementCleanup::classify_with_facts(
            &elem,
            ElementClassFacts {
                has_dtor: |_| false,
                is_trait: |_| false,
                is_heap_class: |id| id == class,
                is_struct_value: |_| false,
            },
            ElementOwnership::owns_objects(),
        );
        assert_eq!(got, ArrayElementCleanup::DtorThenFree(class));
    }

    /// The negative half: an inline struct/enum or a handle releases no slot;
    /// naming `DtorThenFree` would hand `libc::free` an interior pointer.
    #[test]
    fn test_classify_inline_or_handle_class_without_dtor_releases_no_slot() {
        let id = TypeId::new(3);
        for elem in [
            HirType::User(id),
            HirType::Nullable(Box::new(HirType::User(id))),
        ] {
            assert_eq!(
                ArrayElementCleanup::classify_with_facts(
                    &elem,
                    ElementClassFacts {
                        has_dtor: |_| false,
                        is_trait: |_| false,
                        is_heap_class: |_| false,
                        is_struct_value: |_| false,
                    },
                    ElementOwnership::owns_objects(),
                ),
                ArrayElementCleanup::None,
                "{elem:?} is not a heap class and owns no separate slot"
            );
        }
    }

    /// The classifier's answer for a struct element `elem` whose destructor
    /// registry answers `has_dtor`, under `owns`.
    fn classify_struct_slot(
        elem: &HirType,
        has_dtor: bool,
        owns: ElementOwnership,
    ) -> ArrayElementCleanup {
        ArrayElementCleanup::classify_with_facts(
            elem,
            ElementClassFacts {
                has_dtor: |_| has_dtor,
                is_trait: |_| false,
                is_heap_class: |_| false,
                is_struct_value: |_| true,
            },
            owns,
        )
    }

    /// A struct holding storage is torn down where it lies: the slot is the
    /// value, so the walk runs the destructor on its address and frees no
    /// pointer.
    #[test]
    fn test_classify_owned_struct_with_dtor_runs_it_on_the_slot() {
        let id = TypeId::new(3);
        let got = classify_struct_slot(&HirType::User(id), true, ElementOwnership::owns_objects());
        assert_eq!(got, ArrayElementCleanup::ValueDtor(id));
    }

    /// Without the ownership evidence the struct's storage is left alone, and
    /// never read as a class: `DtorThenFree` would free the slot's own bytes.
    #[test]
    fn test_classify_struct_slot_without_evidence_releases_nothing() {
        let id = TypeId::new(3);
        let got = classify_struct_slot(&HirType::User(id), true, ElementOwnership::borrowed());
        assert_eq!(got, ArrayElementCleanup::None);
    }

    /// A struct of plain data owes no teardown, and a nullable struct slot is
    /// declined whatever it holds.
    #[test]
    fn test_classify_plain_or_nullable_struct_slot_releases_nothing() {
        let id = TypeId::new(3);
        let owned = ElementOwnership::owns_objects();
        assert_eq!(
            classify_struct_slot(&HirType::User(id), false, owned),
            ArrayElementCleanup::None
        );
        let nullable = HirType::Nullable(Box::new(HirType::User(id)));
        assert_eq!(
            classify_struct_slot(&nullable, true, owned),
            ArrayElementCleanup::None
        );
    }

    /// An owned `string` element (a collection's stamped backing field)
    /// frees each live slot via `FreeString`.
    #[test]
    fn test_classify_owned_string_element_uses_free_string() {
        let got = ArrayElementCleanup::classify(
            &HirType::String,
            |_| false,
            ElementOwnership {
                strings: SlotOwnership::Owned,
                objects: SlotOwnership::Owned,
            },
        );
        assert_eq!(got, ArrayElementCleanup::FreeString);
    }

    /// A borrowed `string` element (a plain user `string[]`) is left
    /// alone — freeing a possibly-aliased element would double-free.
    #[test]
    fn test_classify_borrowed_string_element_is_none() {
        let got = ArrayElementCleanup::classify(
            &HirType::String,
            |_| false,
            ElementOwnership::borrowed(),
        );
        assert_eq!(got, ArrayElementCleanup::None);
    }

    /// A `Weak<U>` element releases only its weak reference (`WeakDec`),
    /// never a strong dtor/free — a live strong owner still holds `U`.
    #[test]
    fn test_classify_weak_element_uses_weak_dec() {
        let elem = HirType::HeapWeak(Box::new(HirType::User(TypeId::new(4))));
        let got = ArrayElementCleanup::classify(&elem, |_| false, ElementOwnership::owns_objects());
        assert_eq!(got, ArrayElementCleanup::WeakDec);
    }

    /// A `Weak<UserClass>` whose `U` owns a `drop()` MUST still classify as
    /// `WeakDec`, not `DtorThenFree`: the weak arm precedes the class dtor
    /// lookup, so the destructor never fires on a non-owning weak slot
    /// (which would double-free `U` alongside its real strong owner).
    #[test]
    fn test_classify_weak_of_dtor_class_stays_weak_dec_not_owned() {
        let class = TypeId::new(9);
        let elem = HirType::HeapWeak(Box::new(HirType::User(class)));
        // With the object evidence granted, so the weak arm is shown to win
        // over an owned-class arm that is switched on rather than absent.
        let got =
            ArrayElementCleanup::classify(&elem, |c| c == class, ElementOwnership::owns_objects());
        assert_eq!(got, ArrayElementCleanup::WeakDec);
    }

    /// A `dyn Trait` element is a run-time dispatch, not a concrete class's
    /// destructor, and only a caller that can name the trait may ask for it.
    #[test]
    fn test_classify_with_trait_element_is_a_dispatch_only_when_owned() {
        let trait_id = TypeId::new(11);
        let elem = HirType::User(trait_id);
        let owned = ElementOwnership::owns_objects();
        assert_eq!(
            ArrayElementCleanup::classify_with(&elem, |_| false, |c| c == trait_id, owned),
            ArrayElementCleanup::TraitObject(trait_id)
        );
        // Without the ownership evidence the slot is somebody else's; naming a
        // release here would free an object a second owner still holds.
        assert_eq!(
            ArrayElementCleanup::classify(&elem, |_| false, owned),
            ArrayElementCleanup::None
        );
    }

    /// The gate, stated as a test: an owned class with a destructor is a
    /// `DtorThenFree` **only** against evidence. Without it the array frees
    /// its buffer and leaks the objects, which is the direction this whole
    /// module errs in.
    #[test]
    fn test_classify_owned_class_without_evidence_releases_no_slot() {
        let class = TypeId::new(4);
        let elem = HirType::HeapOwned(Box::new(HirType::User(class)));
        let got = ArrayElementCleanup::classify(&elem, |_| true, ElementOwnership::borrowed());
        assert_eq!(got, ArrayElementCleanup::None);
    }

    /// The same element type, with the evidence supplied.
    #[test]
    fn test_classify_owned_class_with_evidence_destructs_each_slot() {
        let class = TypeId::new(4);
        let elem = HirType::HeapOwned(Box::new(HirType::User(class)));
        let got = ArrayElementCleanup::classify(&elem, |_| true, ElementOwnership::owns_objects());
        assert_eq!(got, ArrayElementCleanup::DtorThenFree(class));
    }

    /// `T?[]` — a nullable slot peels to the same class, so the element type
    /// alone would free through it. The evidence is what separates an array
    /// that made its objects from one holding pointers another owner frees.
    #[test]
    fn test_classify_nullable_class_without_evidence_releases_no_slot() {
        let class = TypeId::new(5);
        let elem = HirType::Nullable(Box::new(HirType::User(class)));
        let got = ArrayElementCleanup::classify(&elem, |_| true, ElementOwnership::borrowed());
        assert_eq!(got, ArrayElementCleanup::None);
    }

    /// The two faces are independent: string evidence does not license an
    /// object release, and neither does the reverse.
    #[test]
    fn test_classify_string_evidence_does_not_license_an_object_release() {
        let class = TypeId::new(6);
        let elem = HirType::HeapOwned(Box::new(HirType::User(class)));
        let owns = ElementOwnership {
            strings: SlotOwnership::Owned,
            objects: SlotOwnership::Borrowed,
        };
        assert_eq!(
            ArrayElementCleanup::classify(&elem, |_| true, owns),
            ArrayElementCleanup::None
        );
        assert_eq!(
            ArrayElementCleanup::classify(
                &HirType::String,
                |_| false,
                ElementOwnership::owns_objects()
            ),
            ArrayElementCleanup::None
        );
    }

    /// Every type the terminal arm answers for, under the *widest* evidence and
    /// a registry granting every class a destructor — so a `None` is that arm's
    /// verdict and not a withheld precondition. An arm flipped to a release
    /// would tear down bytes nothing had zeroed, and none of the
    /// tests above would say so — each names the one type it already cared
    /// about.
    #[test]
    fn test_classify_releases_no_slot_for_the_types_the_terminal_arm_answers() {
        let widest = ElementOwnership::owns_objects();
        let cases = [
            HirType::Ptr(None),
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: crate::ty::ArraySize::Static(4),
            },
            HirType::Vec {
                elem: Box::new(HirType::F32),
                lanes: 4,
            },
            HirType::Future(Box::new(HirType::I32)),
            HirType::Range(Box::new(HirType::I64)),
            HirType::TypeParam(0),
            HirType::Error,
            HirType::Unit,
        ];
        for elem in &cases {
            assert_eq!(
                ArrayElementCleanup::classify(elem, |_| true, widest),
                ArrayElementCleanup::None,
                "{elem:?} must release no slot"
            );
        }
    }
}
