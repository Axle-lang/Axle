//! The payload of [`HirType::Tuple`](super::HirType::Tuple) — the element
//! types, and the names they may be written under.
//!
//! # A label is a reading aid, not an identity
//!
//! `(w: i32, h: i32)` and `(i32, i32)` are the **same type**. A label names a
//! position so `size.w` can be written instead of `size.0`; it does not
//! narrow what the value is, and two tuples that agree on their elements
//! agree, whatever their authors called them.
//!
//! That is the whole design, and it decides the awkward cases before they
//! come up: a `(w: i32, h: i32)` flows into an `(i32, i32)` parameter and
//! back, a function may name its results without every caller having to
//! repeat the names, and two libraries that both return a pair of `i32` stay
//! interchangeable. The alternative — labels as part of the type — buys
//! nothing a record does not buy better, and costs a conversion at every
//! boundary between two spellings of the same pair.
//!
//! [`PartialEq`] is written by hand rather than derived precisely so that
//! rule cannot be lost: the derive would compare `labels` too, and every
//! assignability check in sema rides on this impl. `HirType` derives neither
//! `Eq` nor `Hash`, so there is no second relation that could disagree with
//! it.

use std::ops::Deref;
use std::slice::Iter;

use crate::positions::FieldIndex;

use super::HirType;

/// The names written on a tuple's positions, parallel to its elements.
///
/// A list of its own, behind a `Box` in [`TupleShape`], so that a tuple
/// nobody named costs one null pointer rather than an empty `Vec`. `HirType`
/// is embedded in every expression the compiler builds, and almost every
/// tuple in a program is unlabelled — paying 24 bytes each for a list that is
/// empty is a cost the whole HIR carries.
///
/// `transparent`, so the serialised bytes are the bare list's: the stdlib
/// metadata blob is positional and a wrapper must not add a word to it.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct TupleLabels {
    /// One entry per tuple position, `None` where the position is unnamed.
    pub names: Vec<Option<String>>,
}

/// A tuple's elements, and the optional name each was written under.
///
/// `labels` is `None` — nothing was named — or a list exactly as long as
/// `elems`, with `None` at each unnamed position. The constructors are what
/// hold that; nothing else needs to check it.
///
/// The whole struct is the size of the bare `Vec<HirType>` it replaced, which
/// is what keeps `HirType` the size it was.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct TupleShape {
    /// The element types, in written order. Position is the identity: the
    /// `n`-th element is `.n`, labelled or not.
    pub elems: Vec<HirType>,
    /// The names, when any position carried one.
    ///
    /// `#[serde(default)]` because the stdlib metadata blob is read back by a
    /// compiler that may be newer than the one that wrote it, and an absent
    /// field is exactly "nothing was named".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    labels: Option<Box<TupleLabels>>,
}

/// Two tuples are equal when their elements are. See the module doc: this
/// is the rule, and deriving would quietly replace it with a stricter one.
impl PartialEq for TupleShape {
    fn eq(&self, other: &Self) -> bool {
        self.elems == other.elems
    }
}

/// `TupleShape` reads as the element slice everywhere a caller only wants
/// the types — `len`, `get`, `iter`, indexing — so a pattern that binds the
/// payload keeps working without naming the field.
impl Deref for TupleShape {
    type Target = [HirType];

    fn deref(&self) -> &Self::Target {
        &self.elems
    }
}

/// Reading the elements one by one, so `for e in &shape` reads as it did
/// when the payload was the `Vec` itself.
///
/// There is deliberately no `FromIterator`: a `.collect()` into a tuple
/// would build one from element types alone and drop the labels, silently,
/// at every site that rewrites a type. [`TupleShape::map_elems`] is the
/// rewriting form, and it carries them across.
impl<'a> IntoIterator for &'a TupleShape {
    type Item = &'a HirType;
    type IntoIter = Iter<'a, HirType>;

    fn into_iter(self) -> Self::IntoIter {
        self.elems.iter()
    }
}

impl From<Vec<HirType>> for TupleShape {
    fn from(elems: Vec<HirType>) -> Self {
        Self::unlabelled(elems)
    }
}

impl TupleShape {
    /// A tuple nobody named the positions of — `(i32, i32)`.
    pub fn unlabelled(elems: Vec<HirType>) -> Self {
        Self {
            elems,
            labels: None,
        }
    }

    /// A tuple with a name at some or all of its positions.
    ///
    /// A `labels` list of the wrong length is dropped rather than kept:
    /// a partial list would make `index_of` answer about positions it was
    /// never told about. The only producer is type resolution, which builds
    /// the two lists from the same written elements.
    pub fn labelled(elems: Vec<HirType>, labels: Vec<Option<String>>) -> Self {
        if labels.len() != elems.len() || labels.iter().all(Option::is_none) {
            return Self::unlabelled(elems);
        }
        Self {
            elems,
            labels: Some(Box::new(TupleLabels { names: labels })),
        }
    }

    /// Rewrite every element type, keeping the names.
    ///
    /// The form every type-rewriting pass wants — generic substitution,
    /// alias peeling, id remapping. `f` cannot change the element *count*,
    /// which is what keeps the labels parallel to what they name.
    pub fn map_elems(&self, f: impl FnMut(&HirType) -> HirType) -> Self {
        Self {
            elems: self.elems.iter().map(f).collect(),
            labels: self.labels.clone(),
        }
    }

    /// The payload is the size of the `Vec<HirType>` it replaced, so adding
    /// names to the language did not widen every expression's type. Asserted
    /// rather than remarked: `HirType`'s size is pinned by the stdlib
    /// metadata gate, and this is the reason it still holds.
    const _SIZE_IS_UNCHANGED: () = {
        assert!(size_of::<TupleShape>() == size_of::<Vec<HirType>>());
    };

    /// The position `name` was written at, or `None` when no position
    /// carries it.
    pub fn index_of(&self, name: &str) -> Option<FieldIndex> {
        self.labels.as_ref().and_then(|l| {
            l.names
                .iter()
                .position(|n| n.as_deref() == Some(name))
                .map(FieldIndex::at)
        })
    }

    /// The names carried, in order, skipping the positions that have none.
    /// What a diagnostic lists back when a name did not resolve.
    pub fn label_names(&self) -> impl Iterator<Item = &str> {
        self.labels
            .iter()
            .flat_map(|l| l.names.iter())
            .filter_map(Option::as_deref)
    }

    /// The name at position `index`, when it has one.
    pub fn label(&self, index: usize) -> Option<&str> {
        self.labels
            .as_ref()
            .and_then(|l| l.names.get(index))
            .and_then(Option::as_deref)
    }

    /// `true` when at least one position was named — the question a
    /// diagnostic asks before suggesting a name instead of an index.
    pub fn is_labelled(&self) -> bool {
        self.labels.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_eq_ignores_labels_entirely() {
        let bare = TupleShape::unlabelled(vec![HirType::I32, HirType::I32]);
        let named = TupleShape::labelled(
            vec![HirType::I32, HirType::I32],
            vec![Some("w".into()), Some("h".into())],
        );
        assert_eq!(bare, named);
        assert_eq!(named, bare);
    }

    #[test]
    fn test_eq_still_separates_different_elements() {
        let a = TupleShape::labelled(
            vec![HirType::I32, HirType::I32],
            vec![Some("w".into()), Some("h".into())],
        );
        let b = TupleShape::labelled(
            vec![HirType::I32, HirType::I64],
            vec![Some("w".into()), Some("h".into())],
        );
        assert_ne!(a, b);
    }

    #[test]
    fn test_index_of_finds_the_written_position() {
        let t = TupleShape::labelled(
            vec![HirType::I32, HirType::F64],
            vec![Some("w".into()), Some("h".into())],
        );
        assert_eq!(t.index_of("w"), Some(FieldIndex::new(0)));
        assert_eq!(t.index_of("h"), Some(FieldIndex::new(1)));
        assert_eq!(t.index_of("d"), None);
    }

    #[test]
    fn test_labelled_drops_a_list_that_does_not_cover_the_elements() {
        let t = TupleShape::labelled(vec![HirType::I32, HirType::I32], vec![Some("w".into())]);
        assert!(!t.is_labelled(), "a partial list names nothing");
        assert_eq!(t.index_of("w"), None);
    }

    #[test]
    fn test_map_elems_keeps_the_names() {
        let t = TupleShape::labelled(
            vec![HirType::I32, HirType::I32],
            vec![Some("w".into()), Some("h".into())],
        );
        let widened = t.map_elems(|_| HirType::I64);
        assert_eq!(widened.elems, vec![HirType::I64, HirType::I64]);
        assert_eq!(widened.index_of("h"), Some(FieldIndex::new(1)));
    }

    #[test]
    fn test_deref_reads_as_the_element_slice() {
        let t = TupleShape::unlabelled(vec![HirType::I32, HirType::Bool]);
        assert_eq!(t.len(), 2);
        assert_eq!(t.first(), Some(&HirType::I32));
        assert_eq!(t.iter().count(), 2);
    }
}
