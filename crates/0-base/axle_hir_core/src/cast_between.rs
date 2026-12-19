//! Which [`CastKind`] a pair of types names.
//!
//! The one answer to "what does `from → to` lower as", asked by the explicit
//! `as` site, by every implicit conversion a slot or an argument materialises,
//! and by the pass that widens a returned value: the sites cannot disagree on a
//! pair because none of them decides it.
//!
//! The answer is read off the two types alone. A pair of user types needs the
//! program's hierarchy and is classified by the lowering before it asks here.

use std::cmp::Ordering;

use crate::ops::CastKind;
use crate::ty::HirType;

impl CastKind {
    /// Decide which [`CastKind`] lowers `from → to`, or `None` if the pair is
    /// not a supported cast. A pair that keeps its bits (the same type, two integers
    /// of one width that differ in signedness, pointer ↔ pointer) is a
    /// `Reinterpret`; an unsupported pair yields `None` so the caller can
    /// diagnose.
    pub fn between(from: &HirType, to: &HirType) -> Option<CastKind> {
        // Exact match is a no-op reinterpret — keeps `x as T` a trivial
        // pass-through when `x: T`.
        if from == to {
            return Some(CastKind::Reinterpret);
        }
        // Integer → integer, derived from the two widths rather than enumerated: a
        // table of fifty-six ordered pairs is not read, it is trusted, and a missing
        // pair reads as "cannot cast u32 to u64", a rule nobody could have meant.
        // Equal widths differing only in signedness are a `Reinterpret` — the bits
        // do not move, only the reading, which is what the cast says.
        if let (Some(f), Some(t)) = (from.int_kind(), to.int_kind()) {
            return Some(match f.bits().cmp(&t.bits()) {
                Ordering::Less => CastKind::IntWidening,
                Ordering::Greater => CastKind::IntTruncation,
                Ordering::Equal => CastKind::Reinterpret,
            });
        }
        if let Some(kind) = char_integer_cast(from, to) {
            return Some(kind);
        }
        let kind = match (from, to) {
            // int→float for every pair, lossy ones included: the conversion is total
            // and never traps, unlike float→int whose out-of-range is undefined and so
            // must be named by the user. The instruction each direction needs comes
            // from the `signedness` stamp, not the pair.
            _ if from.is_integer() && to.is_float() => CastKind::IntToFloat,
            _ if from.is_float() && to.is_integer() => CastKind::FloatToInt,
            (HirType::F32, HirType::F64) => CastKind::FloatWidening,
            (HirType::F64, HirType::F32) => CastKind::FloatTruncation,
            // A dynamic array decays to its heap buffer's user-data pointer, the FFI
            // seam under `unsafe`. ONLY `array → ptr`: `array → array` would reinterpret
            // the element type and defeat the bounds check, `array → i64` would
            // fabricate an address; `is_reinterpretable_ptr` excludes arrays.
            _ if from.is_dynamic_array() && matches!(to, HirType::Ptr(_)) => CastKind::Reinterpret,
            // Pointer ↔ pointer is still a Reinterpret — the user is
            // explicitly saying "treat this address as a different
            // pointee type". User↔User shapes have already been classified
            // via the hierarchy-aware path in `cast()`.
            _ if is_reinterpretable_ptr(from) && is_reinterpretable_ptr(to) => {
                CastKind::Reinterpret
            }
            // Pointer ↔ i64, for `unsafe` pointer arithmetic
            // (`(p as i64 + i * 4) as ptr<T>`). Only `i64` is accepted as the
            // integer side: `i32 as ptr` would silently truncate on a 64-bit host.
            _ if is_reinterpretable_ptr(from) && matches!(to, HirType::I64) => {
                CastKind::Reinterpret
            }
            _ if matches!(from, HirType::I64) && is_reinterpretable_ptr(to) => {
                CastKind::Reinterpret
            }
            _ => return None,
        };
        Some(kind)
    }
}

/// Width of a `char`: a Unicode codepoint held in 32 bits.
const CHAR_BITS: u32 = 32;

/// The cast between a `char` and an integer, read off the two widths like every
/// integer cast: a codepoint is a 32-bit unsigned number, so `'a' as i32` is the
/// same bits, `'a' as u8` keeps the low byte and `'a' as i64` extends it.
///
/// `as` forces the conversion and checks nothing, so `n as char` may name no
/// codepoint; `char::from(n)` is the spelling that refuses one.
fn char_integer_cast(from: &HirType, to: &HirType) -> Option<CastKind> {
    let ordering = match (from, to) {
        (HirType::Char, other) => CHAR_BITS.cmp(&other.int_kind()?.bits()),
        (other, HirType::Char) => other.int_kind()?.bits().cmp(&CHAR_BITS),
        _ => return None,
    };
    Some(match ordering {
        Ordering::Less => CastKind::IntWidening,
        Ordering::Greater => CastKind::IntTruncation,
        Ordering::Equal => CastKind::Reinterpret,
    })
}

/// Cast-side superset of [`HirType::is_pointer_like`] — adds
/// `Nullable<T>` when `T` is not a value primitive, because such a nullable
/// spends a null sentinel on its payload and is therefore the payload's own
/// representation. The canonical predicate on `HirType` excludes `Nullable`
/// (it's a value-level option, not a memory wrapper).
///
/// A `Nullable<value-primitive>` is **not** a pointer: it lowers to the tagged
/// `{ i1 present, T }` pair, so reinterpreting it as one would reach codegen as
/// a struct where a pointer is expected. A `Nullable<User(id)>` is undecidable
/// from the pair alone and stays on this path; the lowering's nullable-cast gate refuses
/// the ones the program's type table says are tagged.
///
/// Dynamic arrays are deliberately NOT included: a `T[]` carries a
/// `[capacity|length]` header, so reinterpreting it to another array
/// (`i8[] as i32[]`) or to `i64` would silently defeat the bounds
/// check — a memory-safety hole. The only legitimate `array → raw`
/// decay is the FFI seam, taken as an explicit `unsafe`-gated cast on
/// the malloc result, which is already typed `HeapOwned<T>` (a member
/// of `is_pointer_like`), so it never needs the array form.
fn is_reinterpretable_ptr(ty: &HirType) -> bool {
    if matches!(ty, HirType::Ptr(_)) {
        return true;
    }
    if let HirType::Nullable(inner) = ty {
        return !inner.is_tagged_nullable_inner();
    }
    ty.is_pointer_like()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_between_same_type_is_a_reinterpret() {
        assert_eq!(
            CastKind::between(&HirType::I32, &HirType::I32),
            Some(CastKind::Reinterpret)
        );
    }

    #[test]
    fn test_between_integers_reads_the_direction_off_the_widths() {
        assert_eq!(
            CastKind::between(&HirType::I8, &HirType::I64),
            Some(CastKind::IntWidening)
        );
        assert_eq!(
            CastKind::between(&HirType::I64, &HirType::I8),
            Some(CastKind::IntTruncation)
        );
        assert_eq!(
            CastKind::between(&HirType::I32, &HirType::U32),
            Some(CastKind::Reinterpret)
        );
    }

    #[test]
    fn test_between_char_and_integer_treats_char_as_32_bits() {
        assert_eq!(
            CastKind::between(&HirType::Char, &HirType::U8),
            Some(CastKind::IntTruncation)
        );
        assert_eq!(
            CastKind::between(&HirType::Char, &HirType::I64),
            Some(CastKind::IntWidening)
        );
        assert_eq!(
            CastKind::between(&HirType::I32, &HirType::Char),
            Some(CastKind::Reinterpret)
        );
    }

    #[test]
    fn test_between_float_pairs_name_their_direction() {
        assert_eq!(
            CastKind::between(&HirType::F32, &HirType::F64),
            Some(CastKind::FloatWidening)
        );
        assert_eq!(
            CastKind::between(&HirType::F64, &HirType::F32),
            Some(CastKind::FloatTruncation)
        );
        assert_eq!(
            CastKind::between(&HirType::I32, &HirType::F64),
            Some(CastKind::IntToFloat)
        );
        assert_eq!(
            CastKind::between(&HirType::F64, &HirType::I32),
            Some(CastKind::FloatToInt)
        );
    }

    #[test]
    fn test_between_unrelated_pair_is_refused() {
        assert_eq!(CastKind::between(&HirType::Bool, &HirType::String), None);
        assert_eq!(CastKind::between(&HirType::String, &HirType::I32), None);
    }

    /// Only `i64` carries an address: a narrower integer would truncate one.
    #[test]
    fn test_between_pointer_and_narrow_integer_is_refused() {
        let pointer = HirType::Ptr(None);
        assert_eq!(
            CastKind::between(&pointer, &HirType::I64),
            Some(CastKind::Reinterpret)
        );
        assert_eq!(CastKind::between(&HirType::I32, &pointer), None);
    }
}
