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
//! [`ArrayElementCleanup::DtorThenFree`], [`ArrayElementCleanup::TraitObject`]
//! and [`ArrayElementCleanup::FreeBuffer`] **release storage**: run one on a slot
//! another owner still holds and the second release is a double free — a crash
//! in a program with no `unsafe` in it. [`ArrayElementCleanup::CancelTask`] gives
//! up a result another name may still await. So exactly those arms are gated, and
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
use crate::ty::{ArraySize, ElementClassFacts, HirType};
use crate::verdict::RefcountAtomicity;

use crate::verdict::memory::element_ownership::{ElementOwnership, SlotOwnership};

/// Per-element cleanup discriminator for `HirStmtKind::FreeArray`.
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
    /// `HirExprKind::RefcountInc`'s `atomicity` contract. Defaults
    /// to [`RefcountAtomicity::Atomic`]; `hir_analyses::thread_locality`
    /// stamps [`RefcountAtomicity::Plain`] in place.
    RefcountDec(Option<TypeId>, RefcountAtomicity),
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
    /// `HirExprKind::WeakDec`).
    WeakDec,
    /// A `Trait` element — the slot holds a class or a value box whose
    /// concrete destructor is selected at run time from the object's
    /// `__type_id`. Codegen emits the same tag dispatch a trait-typed owned
    /// binding takes: the declarer's destructor (when it has one) then the
    /// release of the object. Carries the trait whose declarer closure is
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
    /// A dynamic-array element (`T[][]`) whose own slots owe nothing: every
    /// non-null slot is a header-prefixed buffer, released through the same
    /// tier-correct buffer free a `T[]` binding's teardown takes.
    ///
    /// Named only under [`ElementOwnership::buffers`]: an inner buffer may be
    /// aliased, borrowed or freed by hand elsewhere, and only a proof that the
    /// array is the one route to it makes its release here the only one. An
    /// inner element that owes a per-slot walk of its own (`Shared<U>[][]`)
    /// keeps `None`: one walk does not reach into another.
    FreeBuffer,
    /// A `Future<T>` element: the slot holds the number of a task's row, and nobody
    /// is left to await it. Codegen gives the task up, as a `CancelFutureHandle` does
    /// for a handle held by a name. A task already awaited has no row, and neither has
    /// the zero of an unwritten slot: giving either up does nothing.
    ///
    /// Named only under [`ElementOwnership::tasks`]: a task given up while somebody
    /// can still await it loses its result.
    CancelTask,
}

/// `true` when the element is an owned heap instance, `HeapOwned<User(class)>`
/// — possibly under a nullable layer. A struct, an enum and a handle stay bare.
fn wraps_owned_class(elem: &HirType) -> bool {
    match elem {
        HirType::HeapOwned(inner) => inner.peel_class_id().is_some(),
        HirType::Nullable(inner) => wraps_owned_class(inner),
        HirType::Bounded { .. }
        | HirType::I8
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
    /// [`Self::FreeString`], [`Self::DtorThenFree`], [`Self::TraitObject`] and
    /// [`Self::FreeBuffer`] release storage, so the new buffer and the old one
    /// would both free it. [`Self::WeakDec`] joins them because a move has no
    /// matching increment — the HIR has no `WeakInc` — while
    /// [`Self::RefcountDec`] does not: the move store raises the strong count
    /// the decrement balances. [`Self::CancelTask`] would give up a task the new
    /// buffer still awaits.
    pub fn releases_a_moved_element(&self) -> bool {
        matches!(
            self,
            Self::FreeString
                | Self::DtorThenFree(_)
                | Self::TraitObject(_)
                | Self::WeakDec
                | Self::ValueDtor(_)
                | Self::FreeBuffer
                | Self::CancelTask
        )
    }

    /// Pick the per-slot cleanup for a dynamic-array element of type `elem`.
    ///
    /// Shared by `drop_insertion` (a local `T[]` at scope exit), `synth_destructors` (an
    /// owned `T[]` field) and `alloc_routing` (whether a `new T[n]` buffer must be zeroed).
    ///
    /// `Shared<U>` and `Weak<U>` match before the plain-class lookup, so a class is routed
    /// by its ownership wrapper and never dropped twice.
    ///
    /// `owns` gates the arms that release storage: [`Self::FreeString`],
    /// [`Self::DtorThenFree`] and [`Self::FreeBuffer`]. An element type says what a slot
    /// is, not who may free it. [`Self::RefcountDec`] and [`Self::WeakDec`] are ungated,
    /// since each balances a count the store incremented.
    ///
    /// `has_dtor(class)` reports whether a user class has a destructor. A heap class
    /// without one still owns its allocation, which the `HeapOwned<User(class)>` spelling
    /// states. A bare `User(class)` needs [`Self::classify_with_facts`] to tell a class
    /// from a struct or a handle.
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

    /// [`Self::FreeBuffer`] when `elem` is a dynamic array the evidence lets
    /// this array free, `None` otherwise.
    ///
    /// Why the walk cannot free an inner buffer twice: `buffers` is granted
    /// only behind a local binding's proof (`drop_insertion::elements`), which
    /// holds when every store moved in a buffer nothing else names and every
    /// other use is a scalar read or write through the slot or a lend to a
    /// callee that keeps nothing. A hand `drop arr[i]` empties its slot, so the
    /// walk meets null there.
    ///
    /// The inner buffer's own slots are judged with no evidence at all: no
    /// proof reaches through two levels, so the one inner shape that still owes
    /// a walk under it — a `Shared<U>` / `Weak<U>` decrement — declines the
    /// release rather than free a buffer whose counts nobody balances. Only the
    /// bare `T[]` slot is admitted, which leaks on any other spelling.
    fn of_buffer_slot(elem: &HirType, owns: ElementOwnership) -> Option<Self> {
        let HirType::Array {
            size: ArraySize::Dynamic,
            elem: inner,
        } = elem
        else {
            return None;
        };
        let owned = matches!(owns.buffers, SlotOwnership::Owned);
        let inner_owes_nothing =
            Self::classify(inner, |_| false, ElementOwnership::borrowed()) == Self::None;
        (owned && inner_owes_nothing).then_some(Self::FreeBuffer)
    }

    /// [`Self::classify`] for a caller that can also tell a trait from a
    /// concrete class.
    ///
    /// The trait answer needs the program's type table, which
    /// [`Self::classify`] deliberately does not carry: a `Trait` slot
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
        // A slot that may be null counts like one that may not: the walk skips a
        // null slot, and `peel_class_id` sees through `Nullable` too, so the
        // class arm below would free a handle other owners still count on.
        if elem.is_strong_refcounted() {
            // Carry the inner class id only when it owns a destructor, so
            // codegen runs it before `axle_shared_free` on the last drop.
            let class = elem.peel_class_id().filter(|&c| facts.answers(c).has_dtor);
            return Self::RefcountDec(class, RefcountAtomicity::default());
        }

        // Order matters: `peel_class_id` looks through `HeapWeak`, `Borrow` and struct
        // ids, so each of the three arms below must come before the class arm.
        if elem.is_weak_handle() {
            return Self::WeakDec;
        }

        if matches!(elem, HirType::Borrow(_)) {
            return Self::None;
        }

        if let Some(verdict) = Self::of_struct_slot(elem, &facts, owns) {
            return verdict;
        }

        // An owned class frees each live slot. `peel_class_id` cannot tell an owned
        // slot from a borrowed one, so the object evidence gates this arm.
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
        if let Some(verdict) = Self::of_buffer_slot(elem, owns) {
            return verdict;
        }
        if elem.is_future_handle() && matches!(owns.tasks, SlotOwnership::Owned) {
            return Self::CancelTask;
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

            // A static array, a vector and a tuple are stored inline, so the
            // buffer's own free releases them. A dynamic array declined above:
            // the caller withheld the buffer evidence, or its own slots owe a
            // walk.
            HirType::Array { .. } | HirType::Vec { .. } | HirType::Tuple(_) => Self::None,

            // A task somebody else may still await: the caller withheld the
            // evidence. A function's code and a range's bounds are nobody's.
            HirType::Future(_) | HirType::Function(_) | HirType::Range(_) => Self::None,

            // Scalars, and the two types no slot holds a live value of.
            HirType::Bounded { .. }
            | HirType::I8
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
    use crate::positions::TypeParamIndex;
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

    /// `(Shared<U> | null)[]` and `(Weak<U> | null)[]` give back a count, never
    /// the object, whatever is proven about who owns the slots.
    #[test]
    fn test_classify_nullable_handle_gives_back_its_count() {
        let class = TypeId::new(7);
        let object = || Box::new(HirType::User(class));
        let maybe = |handle| HirType::Nullable(Box::new(handle));
        let counted = ArrayElementCleanup::RefcountDec(Some(class), RefcountAtomicity::default());

        for owns in [ElementOwnership::borrowed(), every_slot_owned()] {
            let shared = maybe(HirType::HeapShared(object()));
            let weak = maybe(HirType::HeapWeak(object()));
            assert_eq!(
                ArrayElementCleanup::classify(&shared, |c| c == class, owns),
                counted
            );
            assert_eq!(
                ArrayElementCleanup::classify(&weak, |c| c == class, owns),
                ArrayElementCleanup::WeakDec
            );
        }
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
        let got = ArrayElementCleanup::classify(&HirType::I32, |_| true, every_slot_owned());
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
        let got = ArrayElementCleanup::classify(&HirType::String, |_| false, every_slot_owned());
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

    /// A `Trait` element is a run-time dispatch, not a concrete class's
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

    /// A borrowed element names an object another owner releases: no evidence
    /// about the array makes its slots the owner.
    #[test]
    fn test_classify_borrowed_class_element_with_evidence_releases_no_slot() {
        let class = TypeId::new(4);
        let elem = HirType::Borrow(Box::new(HirType::User(class)));
        let got = ArrayElementCleanup::classify(&elem, |_| true, every_slot_owned());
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
            ..ElementOwnership::borrowed()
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
        let widest = every_slot_owned();
        let cases = [
            HirType::Ptr(None),
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Static(4),
            },
            // A buffer whose own slots owe a decrement: one walk does not reach
            // into another.
            dynamic(HirType::HeapShared(Box::new(HirType::User(TypeId::new(2))))),
            HirType::Nullable(Box::new(dynamic(HirType::I32))),
            HirType::Vec {
                elem: Box::new(HirType::F32),
                lanes: 4,
            },
            HirType::Nullable(Box::new(HirType::Future(Box::new(HirType::I32)))),
            HirType::Range(Box::new(HirType::I64)),
            HirType::TypeParam(TypeParamIndex::new(0)),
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

    /// Every evidence face granted: the widest walk a caller can earn.
    fn every_slot_owned() -> ElementOwnership {
        ElementOwnership::of_every_slot(SlotOwnership::Owned)
    }

    /// A dynamic array of `elem`.
    fn dynamic(elem: HirType) -> HirType {
        HirType::Array {
            elem: Box::new(elem),
            size: ArraySize::Dynamic,
        }
    }

    // ── ArrayElementCleanup::FreeBuffer ─────────────────────────────
    //
    // A `T[][]` slot is a buffer: freed by the walk only when the buffer
    // evidence says the array is the one route to it.

    /// The buffer evidence is what names the release.
    #[test]
    fn test_classify_buffer_slot_with_buffer_evidence_frees_each_buffer() {
        let owns = ElementOwnership {
            buffers: SlotOwnership::Owned,
            ..ElementOwnership::borrowed()
        };
        for inner in [HirType::I32, HirType::F64, dynamic(HirType::I64)] {
            assert_eq!(
                ArrayElementCleanup::classify(&dynamic(inner.clone()), |_| true, owns),
                ArrayElementCleanup::FreeBuffer,
                "a buffer of {inner:?} owes nothing of its own"
            );
        }
    }

    /// The object evidence a class field or an enum payload holds does not
    /// license a buffer release: their authors free inner buffers by hand.
    #[test]
    fn test_classify_buffer_slot_under_object_evidence_releases_no_slot() {
        let elem = dynamic(HirType::I32);
        for owns in [
            ElementOwnership::owns_objects(),
            ElementOwnership::borrowed(),
        ] {
            assert_eq!(
                ArrayElementCleanup::classify(&elem, |_| true, owns),
                ArrayElementCleanup::None
            );
        }
        // A pointer to one array value is not a header-bearing buffer slot.
        assert_eq!(
            ArrayElementCleanup::classify(
                &HirType::HeapOwned(Box::new(elem)),
                |_| true,
                every_slot_owned()
            ),
            ArrayElementCleanup::None
        );
    }

    /// A buffer moved into another buffer would be freed by both walks.
    #[test]
    fn test_free_buffer_releases_a_moved_element() {
        assert!(ArrayElementCleanup::FreeBuffer.releases_a_moved_element());
    }

    // ── ArrayElementCleanup::CancelTask ─────────────────────────────

    /// The task evidence names the release, whatever the task hands back.
    #[test]
    fn test_classify_task_slot_with_task_evidence_gives_the_task_up() {
        let owns = ElementOwnership {
            tasks: SlotOwnership::Owned,
            ..ElementOwnership::borrowed()
        };
        for result in [
            HirType::Unit,
            HirType::I32,
            HirType::String,
            dynamic(HirType::I64),
        ] {
            assert_eq!(
                ArrayElementCleanup::classify(&HirType::Future(Box::new(result)), |_| true, owns),
                ArrayElementCleanup::CancelTask,
            );
        }
    }

    /// Who holds the objects of an aggregate says nothing about who awaits its tasks.
    #[test]
    fn test_classify_task_slot_under_object_evidence_releases_no_slot() {
        assert_eq!(
            ArrayElementCleanup::classify(
                &HirType::Future(Box::new(HirType::I32)),
                |_| true,
                ElementOwnership::owns_objects()
            ),
            ArrayElementCleanup::None,
        );
    }

    /// A task moved into another buffer is awaited there.
    #[test]
    fn test_cancel_task_releases_a_moved_element() {
        assert!(ArrayElementCleanup::CancelTask.releases_a_moved_element());
    }
}
