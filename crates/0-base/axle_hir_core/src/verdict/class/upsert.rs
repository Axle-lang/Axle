//! The `@upsert` vocabulary: the part each method of a keyed container plays in
//! a lookup-then-update, and the five of them resolved against one container.
//!
//! Entry invariant: a role is the author's claim about a method, decoded once
//! from its annotation word. Exit: `hir_passes::upsert_idiom` reads a complete
//! [`MapUpsertOps`] or nothing.

use crate::ids::MethodId;

/// The part a method plays in a keyed container's lookup-then-update, as the
/// method's author declared it with `@upsert("…")`.
///
/// **The compiler knows these five roles and no method names.** A container
/// that declares all five earns the fusion in `hir_passes::upsert_idiom`,
/// whether it is the stdlib's `HashMap`, a user's own open-addressed table, or
/// something not yet written; a container that declares none is untouched. The
/// vocabulary is the language's, the spellings are the library's — which is why
/// renaming `getOrDefault` breaks nothing and deleting its annotation only
/// costs a probe.
///
/// The role is a *claim about behaviour*, and the fusion is sound only if it
/// holds. Each variant states what its method must do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum UpsertRole {
    /// `(key, default) : V` — probe, then answer the stored value or `default`.
    /// **Mutates nothing.**
    Lookup,
    /// `(key, value)` — probe, then store, taking ownership of `key` as needed.
    /// May grow the container, so it may invalidate every slot.
    Insert,
    /// `(key) : i64` — the probe alone: the slot holding `key`, or a negative
    /// answer when it is absent. **Mutates nothing**, and its answer must name
    /// the same slot [`Self::Lookup`] would have read.
    Probe,
    /// `(slot, default) : V` — the value at `slot`, or `default` when the slot
    /// is negative. **No probe**, so the answer must not depend on the key.
    SlotRead,
    /// `(slot, value)` — store `value` at `slot`. **No probe, and no insert**,
    /// therefore no growth and no rehash: that is what keeps a slot obtained
    /// from [`Self::Probe`] valid across it.
    SlotWrite,
}

impl UpsertRole {
    /// The role a `@upsert("…")` argument names, or `None` for a word this
    /// vocabulary does not contain.
    ///
    /// The single decoding point: the words are the language's surface for the
    /// variants, so nothing else may spell them.
    pub fn from_word(word: &str) -> Option<Self> {
        match word {
            "lookup" => Some(Self::Lookup),
            "insert" => Some(Self::Insert),
            "probe" => Some(Self::Probe),
            "slot_read" => Some(Self::SlotRead),
            "slot_write" => Some(Self::SlotWrite),
            _ => None,
        }
    }
}

/// The five roles resolved against one container type's method table.
///
/// [`MethodId`] rather than [`FunctionId`](axle_hir_core::ids::FunctionId) because both
/// jobs want the slot: a `HirCallTarget::Method` names one, so the pair is
/// recognised by comparing slots and the replacement is emitted from them. A
/// `FunctionId` would have to be resolved on the way in and resolved back on
/// the way out, for nothing.
///
/// Two are matched — a [`UpsertRole::Lookup`] call followed by an
/// [`UpsertRole::Insert`] call is the pair the pass rewrites — and three are
/// emitted. Held together because a partial set is unusable: the rewrite needs
/// all three emit targets, and recognising the pair without them would find
/// work it cannot do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapUpsertOps {
    /// The [`UpsertRole::Lookup`] method.
    pub lookup: MethodId,
    /// The [`UpsertRole::Insert`] method.
    pub update: MethodId,
    /// The [`UpsertRole::Probe`] method.
    pub locate: MethodId,
    /// The [`UpsertRole::SlotRead`] method.
    pub value_at: MethodId,
    /// The [`UpsertRole::SlotWrite`] method.
    pub set_value_at: MethodId,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each `@upsert` word names exactly one role. A swapped arm would fuse a
    /// lookup into a store, so every word is pinned to its own variant.
    #[test]
    fn test_upsert_role_from_word_decodes_each_word_to_its_role() {
        assert_eq!(UpsertRole::from_word("lookup"), Some(UpsertRole::Lookup));
        assert_eq!(UpsertRole::from_word("insert"), Some(UpsertRole::Insert));
        assert_eq!(UpsertRole::from_word("probe"), Some(UpsertRole::Probe));
        assert_eq!(
            UpsertRole::from_word("slot_read"),
            Some(UpsertRole::SlotRead)
        );
        assert_eq!(
            UpsertRole::from_word("slot_write"),
            Some(UpsertRole::SlotWrite)
        );
    }

    /// The words are matched whole and exactly: a near miss, a hyphenated form
    /// or a method's own camel-case spelling is no role, so the container is
    /// left alone rather than fused on a guess.
    #[test]
    fn test_upsert_role_from_word_refuses_a_near_miss_and_a_method_name() {
        assert_eq!(UpsertRole::from_word("Lookup"), None);
        assert_eq!(UpsertRole::from_word("lookups"), None);
        assert_eq!(UpsertRole::from_word("slot-read"), None);
        assert_eq!(UpsertRole::from_word("getOrDefault"), None);
        assert_eq!(UpsertRole::from_word(""), None);
    }
}
