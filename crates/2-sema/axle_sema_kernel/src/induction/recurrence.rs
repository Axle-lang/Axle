//! Affine recurrences — the value an expression takes on each iteration of a
//! loop nest.
//!
//! A [`Recurrence`] is `invariant + Σ stride_l · j_l`: a [`Poly`] over the
//! caller's invariant keys, plus, for each loop level `l`, a literal stride
//! times that level's iteration number `j_l` (0 on its first iteration). An
//! induction `i` of a loop starting at `first` and stepping by `s` is
//! `first + s·j`; a cursor bumped by `k` once per iteration is `entry + k·j`;
//! an index built from either by `+`, `-`, a literal factor or a literal shift
//! stays one.
//!
//! The strides are literal on purpose: a stride that is itself a value would
//! make the covered range a product of two unknowns, which neither the
//! precheck nor the wrap argument in [`super::span`] can bound. Multiplying two
//! recurrences is therefore defined only when one of them has no stride.
//!
//! Like [`Poly`], the arithmetic is the ring of integers, so a recurrence and
//! the machine value it describes agree modulo `2^n` for every width `n`.

use std::collections::BTreeMap;

use super::poly::{Poly, COEFF_BOUND};

/// Identifies one loop level in the caller's numbering.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LevelId(pub u32);

/// `invariant + Σ stride_l · j_l`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Recurrence<K: Ord> {
    invariant: Poly<K>,
    strides: BTreeMap<LevelId, i128>,
}

impl<K: Ord + Clone> Recurrence<K> {
    /// A value that does not change across iterations.
    pub fn invariant(value: Poly<K>) -> Self {
        Self {
            invariant: value,
            strides: BTreeMap::new(),
        }
    }

    /// `start + step · j_level` — an induction, or a cursor bumped once per
    /// iteration.
    pub fn counter(start: Poly<K>, level: LevelId, step: i128) -> Self {
        let mut strides = BTreeMap::new();
        if step != 0 {
            strides.insert(level, step);
        }
        Self {
            invariant: start,
            strides,
        }
    }

    /// The part that does not move with any iteration number.
    pub fn invariant_part(&self) -> &Poly<K> {
        &self.invariant
    }

    /// The literal stride of each level that moves the value.
    pub fn strides(&self) -> impl Iterator<Item = (LevelId, i128)> + '_ {
        self.strides.iter().map(|(l, s)| (*l, *s))
    }

    /// The stride of `level`, 0 when the value does not move with it.
    pub fn stride_of(&self, level: LevelId) -> i128 {
        self.strides.get(&level).copied().unwrap_or(0)
    }

    /// Whether any level moves the value.
    pub fn moves(&self) -> bool {
        !self.strides.is_empty()
    }

    /// `self + other`.
    pub fn add(&self, other: &Self) -> Option<Self> {
        let mut out = Self::invariant(self.invariant.add(&other.invariant)?);
        out.strides = self.strides.clone();
        for (level, stride) in &other.strides {
            let entry = out.strides.entry(*level).or_insert(0);
            *entry = entry.checked_add(*stride)?;
            if *entry == 0 {
                out.strides.remove(level);
            }
        }
        Some(out)
    }

    /// `self - other`.
    pub fn sub(&self, other: &Self) -> Option<Self> {
        self.add(&other.scale(-1)?)
    }

    /// `factor · self`.
    pub fn scale(&self, factor: i128) -> Option<Self> {
        let mut out = Self::invariant(self.invariant.scale(factor)?);
        for (level, stride) in &self.strides {
            let scaled = stride.checked_mul(factor)?;
            if scaled != 0 {
                out.strides.insert(*level, scaled);
            }
        }
        Some(out)
    }

    /// `self · other`, defined when one side has no stride and, if the other
    /// moves, the stationary side is a constant — a stride stays literal.
    pub fn mul(&self, other: &Self) -> Option<Self> {
        match (self.moves(), other.moves()) {
            (false, false) => Some(Self::invariant(self.invariant.mul(&other.invariant)?)),
            (true, false) => self.times_stationary(&other.invariant),
            (false, true) => other.times_stationary(&self.invariant),
            (true, true) => None,
        }
    }

    /// `self · 2^shift`, or `None` past [`COEFF_BOUND`] — the bound
    /// [`Poly::shl`] holds too, and the one that keeps `2^127` from reading as
    /// the negative `i128::MIN`.
    pub fn shl(&self, shift: u32) -> Option<Self> {
        let factor = 1i128.checked_shl(shift).filter(|f| *f <= COEFF_BOUND)?;
        self.scale(factor)
    }

    fn times_stationary(&self, factor: &Poly<K>) -> Option<Self> {
        if !factor.is_constant() {
            return None;
        }
        self.scale(factor.constant_term())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn poly(key: char) -> Poly<char> {
        Poly::key(key)
    }

    /// `(y·8 + x)·16 + lane`, the `BlockBatch.fill` index, over the level of `x`.
    #[test]
    fn test_recurrence_product_over_a_sum_distributes_the_stride() {
        let level = LevelId(0);
        let x = Recurrence::counter(Poly::zero(), level, 1);
        let y8 = Recurrence::invariant(poly('y').scale(8).unwrap());
        let idx = y8
            .add(&x)
            .unwrap()
            .mul(&Recurrence::invariant(Poly::constant(16).unwrap()))
            .unwrap()
            .add(&Recurrence::invariant(poly('l')))
            .unwrap();
        assert_eq!(idx.stride_of(level), 16);
        let expected = poly('y').scale(128).unwrap().add(&poly('l')).unwrap();
        assert_eq!(idx.invariant_part(), &expected);
    }

    #[test]
    fn test_recurrence_product_of_a_counter_and_a_value_is_refused() {
        let x = Recurrence::counter(Poly::zero(), LevelId(0), 1);
        let w = Recurrence::invariant(poly('w'));
        assert_eq!(x.mul(&w), None);
    }

    #[test]
    fn test_recurrence_opposite_strides_cancel() {
        let level = LevelId(1);
        let up = Recurrence::counter(poly('a'), level, 3);
        let down = Recurrence::counter(poly('b'), level, 3);
        let diff = up.sub(&down).unwrap();
        assert!(!diff.moves());
    }
}
