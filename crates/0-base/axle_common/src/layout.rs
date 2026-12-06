//! Record layout — where each field of an aggregate sits, given the size
//! and alignment of each one and a policy saying how to arrange them.
//!
//! # Role
//!
//! The arithmetic every back-end repeats when it lays a record out: order
//! the fields, round each offset up to the field's alignment, and round
//! the total up to the record's. Three policies cover what a language
//! needs to express about an aggregate — pack it for density, keep it in
//! the order it was written because something outside computes offsets
//! from that order, or refuse padding entirely.
//!
//! Target arithmetic rather than analysis, which is what puts it here beside
//! [`crate::strength_reduce`] and [`crate::target`] instead of in a semantic
//! kernel: the input is numbers, the output is numbers, and it proves nothing
//! about a program. Which policy a given type earns, and where the numbers came
//! from, is the caller's decision — this module only solves the one it is
//! handed.
//!
//! # Entry / exit invariants
//!
//! Entry: every [`FieldShape`] carries an alignment; zero has no meaning and
//! would divide by it, so it is corrected to `1` rather than propagated,
//! because the alternative is a panic in a solver whose whole output is
//! arithmetic. The rounding assumes a power of two, which the solver does not
//! check: a caller passes the target's alignments.
//!
//! Exit: [`RecordLayout::slots`] is a genuine permutation of
//! `0..fields.len()`, and `offsets[i]` is the byte offset of the field
//! **as declared** at index `i` — not of the slot it moved to. Every
//! reader wants "where did field `i` go", and none asks "what lives in
//! slot `n`", so both tables answer in the declared direction.
//!
//! # What the caller must not confuse
//!
//! `slots` is meaningful whenever the *relative order* of the shapes is
//! right. `offsets` / `size` / `align` are meaningful only when the shapes
//! are the target's actual sizes and alignments. A caller holding a coarse
//! proxy — good enough to sort by, not to measure with — may read the
//! first and must not publish the rest.

/// One field's footprint, as the target lays it out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldShape {
    /// Byte size the field occupies.
    pub size: u64,
    /// Byte alignment the field requires. Corrected to `1` when zero.
    pub align: u64,
}

impl FieldShape {
    /// A shape with the given size and alignment.
    pub fn new(size: u64, align: u64) -> Self {
        Self { size, align }
    }

    /// The alignment to lay this field out on: its own, or `1` when it
    /// declares none. Zero would divide by zero in the rounding below,
    /// and a field that must sit anywhere is a field that may sit at the
    /// next free byte — so the correction is the permissive one, and it
    /// cannot move a well-formed field.
    fn effective_align(self) -> u64 {
        if self.align == 0 {
            1
        } else {
            self.align
        }
    }
}

/// How a record's fields are arranged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutPolicy {
    /// Sort by descending alignment, then lay out with padding. Closes the
    /// holes declaration order leaves behind — `{ i8, i64, i8 }` costs 24
    /// bytes as written and 16 packed — at the price of an order nothing
    /// outside the language may assume.
    PackByAlign,
    /// Keep declaration order, pad each field to its alignment. What C
    /// does, and therefore the only arrangement something computing
    /// offsets from a header file can be handed.
    SourceOrder,
    /// Keep declaration order and emit **no** padding: every field sits
    /// immediately after the previous one and the record aligns to 1. For
    /// a wire format or an on-disk header, where the bytes are the
    /// contract and the CPU's preference is not.
    NoPadding,
}

/// Where every field of one record ended up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordLayout {
    /// `slots[i]` is the physical position of the field declared at `i` —
    /// the identity permutation for every policy but
    /// [`LayoutPolicy::PackByAlign`].
    pub slots: Vec<u32>,
    /// `offsets[i]` is the byte offset of the field declared at `i`.
    pub offsets: Vec<u64>,
    /// Total byte size, rounded up to `align`.
    pub size: u64,
    /// The record's own alignment: the widest of its fields' (and `1`
    /// under [`LayoutPolicy::NoPadding`], which promises none).
    pub align: u64,
}

impl RecordLayout {
    /// `true` when no field moved — the layout a reader gets by walking
    /// the declaration. Worth asking because a table of these is usually
    /// stored with the identity omitted, absent meaning "as declared".
    pub fn is_identity_order(&self) -> bool {
        self.slots.iter().enumerate().all(|(i, s)| *s as usize == i)
    }
}

/// Round `offset` up to the next multiple of `align`.
///
/// `align` is always the corrected, non-zero value from
/// [`FieldShape::effective_align`], so the division is safe by
/// construction rather than by hope.
fn align_up(offset: u64, align: u64) -> u64 {
    debug_assert!(align > 0, "alignment is corrected to at least 1 before use");
    let rem = offset % align;
    if rem == 0 {
        offset
    } else {
        offset.saturating_add(align - rem)
    }
}

/// The order the fields are laid out in, as a list of declared indices.
///
/// The sort is **stable** on descending alignment, so fields of equal
/// alignment keep the order they were written in. That is not a detail: it
/// is what makes the packing deterministic across runs and reviewable
/// against the source, and it means a record whose fields are already in
/// descending-alignment order is left exactly as declared.
fn placement_order(fields: &[FieldShape], policy: LayoutPolicy) -> Vec<usize> {
    let mut order: Vec<usize> = (0..fields.len()).collect();
    if matches!(policy, LayoutPolicy::PackByAlign) {
        order.sort_by(|a, b| {
            fields[*b]
                .effective_align()
                .cmp(&fields[*a].effective_align())
        });
    }
    order
}

/// Lay `fields` out under `policy`, behind an optional `head` occupying
/// offset zero.
///
/// `head` is the implicit leading member a language may prepend — a type
/// tag, a vtable pointer — which participates in the size and the
/// alignment and shifts every declared field, but has no index of its own
/// and appears in neither returned table. Passing `None` lays the record
/// out with nothing in front.
///
/// The record's alignment is the widest field's, which is what makes the
/// total a multiple of it and an array of the record correctly aligned at
/// every element. [`LayoutPolicy::NoPadding`] is the exception in both
/// halves: alignment `1`, and no rounding anywhere.
pub fn solve(
    head: Option<FieldShape>,
    fields: &[FieldShape],
    policy: LayoutPolicy,
) -> RecordLayout {
    let packed = matches!(policy, LayoutPolicy::NoPadding);

    let mut align: u64 = 1;
    if !packed {
        if let Some(h) = head {
            align = align.max(h.effective_align());
        }
        for f in fields {
            align = align.max(f.effective_align());
        }
    }

    let mut cursor: u64 = head.map_or(0, |h| h.size);
    let mut offsets = vec![0u64; fields.len()];
    let mut slots = vec![0u32; fields.len()];

    for (slot, declared) in placement_order(fields, policy).into_iter().enumerate() {
        let f = fields[declared];
        if !packed {
            cursor = align_up(cursor, f.effective_align());
        }
        offsets[declared] = cursor;
        slots[declared] = slot as u32;
        cursor = cursor.saturating_add(f.size);
    }

    let size = if packed {
        cursor
    } else {
        align_up(cursor, align)
    };
    RecordLayout {
        slots,
        offsets,
        size,
        align,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const I8: FieldShape = FieldShape { size: 1, align: 1 };
    const I32: FieldShape = FieldShape { size: 4, align: 4 };
    const I64: FieldShape = FieldShape { size: 8, align: 8 };

    /// The canonical example: `{ i8, i64, i8 }` costs 24 bytes as declared
    /// and 16 packed. Both halves are asserted, because the claim is a
    /// difference and one number alone proves nothing.
    #[test]
    fn test_solve_mixed_record_packs_smaller_than_source_order() {
        let fields = [I8, I64, I8];

        let c = solve(None, &fields, LayoutPolicy::SourceOrder);
        assert_eq!(c.offsets, vec![0, 8, 16]);
        assert_eq!(c.size, 24);
        assert_eq!(c.align, 8);
        assert!(c.is_identity_order());

        let packed = solve(None, &fields, LayoutPolicy::PackByAlign);
        assert_eq!(packed.size, 16);
        assert_eq!(packed.align, 8);
        // `w` led, so the two `i8`s follow it at 8 and 9.
        assert_eq!(packed.offsets, vec![8, 0, 9]);
        assert_eq!(packed.slots, vec![1, 0, 2]);
    }

    #[test]
    fn test_solve_no_padding_lays_fields_end_to_end() {
        let r = solve(None, &[FieldShape::new(2, 2), I32], LayoutPolicy::NoPadding);
        assert_eq!(r.offsets, vec![0, 2], "no field is rounded up");
        assert_eq!(r.size, 6, "and the total is the bare sum");
        assert_eq!(r.align, 1, "a packed record promises no alignment");
    }

    /// The same record under the other two policies, so the packed
    /// assertion above is a difference rather than a number.
    #[test]
    fn test_solve_source_order_pads_where_no_padding_does_not() {
        let r = solve(
            None,
            &[FieldShape::new(2, 2), I32],
            LayoutPolicy::SourceOrder,
        );
        assert_eq!(r.offsets, vec![0, 4], "the i32 is rounded up to 4");
        assert_eq!(r.size, 8);
        assert_eq!(r.align, 4);
    }

    #[test]
    fn test_solve_head_shifts_every_field_and_joins_the_alignment() {
        let tag = FieldShape::new(4, 4);
        let r = solve(Some(tag), &[I64], LayoutPolicy::SourceOrder);
        assert_eq!(
            r.offsets,
            vec![8],
            "the i64 clears the 4-byte tag and rounds to 8"
        );
        assert_eq!(r.size, 16);
        assert_eq!(r.align, 8);
    }

    #[test]
    fn test_solve_pack_by_align_is_stable_within_one_alignment() {
        // Four equally-aligned fields must come back in declaration order:
        // an unstable sort would make the layout depend on the sort's
        // internals, so the same source could pack two ways.
        let fields = [I32, I32, I32, I32];
        let r = solve(None, &fields, LayoutPolicy::PackByAlign);
        assert_eq!(r.slots, vec![0, 1, 2, 3]);
        assert_eq!(r.offsets, vec![0, 4, 8, 12]);
        assert!(r.is_identity_order());
    }

    #[test]
    fn test_solve_slots_are_a_permutation() {
        let fields = [I8, I64, I32, I8, I64];
        let r = solve(None, &fields, LayoutPolicy::PackByAlign);
        let mut seen = r.slots.clone();
        seen.sort_unstable();
        assert_eq!(
            seen,
            vec![0, 1, 2, 3, 4],
            "every slot is claimed exactly once"
        );
    }

    #[test]
    fn test_solve_empty_record_is_empty() {
        let r = solve(None, &[], LayoutPolicy::SourceOrder);
        assert_eq!(r.size, 0);
        assert_eq!(r.align, 1);
        assert!(r.offsets.is_empty());
        assert!(r.slots.is_empty());
        assert!(r.is_identity_order());
    }

    /// A zero alignment is corrected rather than propagated: the solver's
    /// whole output is arithmetic, and dividing by it is the one input
    /// that turns a wrong number into a crash.
    #[test]
    fn test_solve_zero_alignment_is_corrected_to_one() {
        let r = solve(
            None,
            &[FieldShape::new(3, 0), FieldShape::new(1, 1)],
            LayoutPolicy::SourceOrder,
        );
        assert_eq!(r.offsets, vec![0, 3]);
        assert_eq!(r.size, 4);
        assert_eq!(r.align, 1);
    }

    #[test]
    fn test_align_up_rounds_only_when_it_must() {
        assert_eq!(align_up(0, 8), 0);
        assert_eq!(align_up(8, 8), 8);
        assert_eq!(align_up(9, 8), 16);
        assert_eq!(align_up(1, 1), 1);
    }
}
