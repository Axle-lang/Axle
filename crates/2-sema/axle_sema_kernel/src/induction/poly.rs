//! Sparse integer polynomials over opaque keys — the value of a loop-invariant
//! expression, in a form two expressions can be compared by.
//!
//! A key stands for a value that does not change while the loop runs (a local
//! the body never writes, a parameter, a field of an unwritten place); a
//! [`Monomial`] is a product of keys; a [`Poly`] maps each monomial to its
//! integer coefficient, the empty monomial holding the constant. The algebra is
//! the ring of integers, so every identity it states holds modulo `2^n` too:
//! two expressions whose polynomials are equal compute the same machine value
//! whatever width their arithmetic wraps at.
//!
//! Every operation is **checked**. A coefficient past [`COEFF_BOUND`] or a
//! polynomial past [`MAX_TERMS`] / [`MAX_DEGREE`] is `None`, which a caller reads
//! as "this expression has no canonical form" — never as a value.

use std::collections::BTreeMap;

/// Largest coefficient magnitude a polynomial keeps. Far inside `i128`, so the
/// sum or product of two in-bound coefficients is computed exactly before it is
/// compared against the bound.
pub const COEFF_BOUND: i128 = 1 << 100;

/// Most distinct monomials one polynomial may hold.
pub const MAX_TERMS: usize = 16;

/// Highest degree a monomial may reach.
pub const MAX_DEGREE: usize = 4;

/// A product of keys, sorted, so two spellings of one product are one value.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Monomial<K: Ord> {
    keys: Vec<K>,
}

impl<K: Ord + Clone> Monomial<K> {
    /// The empty product: the constant term's monomial.
    pub fn unit() -> Self {
        Self { keys: Vec::new() }
    }

    /// The monomial of one key.
    pub fn of(key: K) -> Self {
        Self { keys: vec![key] }
    }

    /// Whether this is the constant term's monomial.
    pub fn is_unit(&self) -> bool {
        self.keys.is_empty()
    }

    /// The keys multiplied, in sorted order.
    pub fn keys(&self) -> &[K] {
        &self.keys
    }

    fn times(&self, other: &Self) -> Option<Self> {
        if self.keys.len() + other.keys.len() > MAX_DEGREE {
            return None;
        }
        let mut keys = self.keys.clone();
        keys.extend(other.keys.iter().cloned());
        keys.sort();
        Some(Self { keys })
    }
}

/// `Σ coefficient · monomial`, zero coefficients never stored.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Poly<K: Ord> {
    terms: BTreeMap<Monomial<K>, i128>,
}

impl<K: Ord + Clone> Default for Poly<K> {
    fn default() -> Self {
        Self::zero()
    }
}

impl<K: Ord + Clone> Poly<K> {
    /// The polynomial `0`.
    pub fn zero() -> Self {
        Self {
            terms: BTreeMap::new(),
        }
    }

    /// The constant `value`, or `None` past [`COEFF_BOUND`].
    pub fn constant(value: i128) -> Option<Self> {
        let mut p = Self::zero();
        p.accumulate(Monomial::unit(), value)?;
        Some(p)
    }

    /// The polynomial `key`.
    pub fn key(key: K) -> Self {
        let mut terms = BTreeMap::new();
        terms.insert(Monomial::of(key), 1);
        Self { terms }
    }

    /// The constant term.
    pub fn constant_term(&self) -> i128 {
        self.terms.get(&Monomial::unit()).copied().unwrap_or(0)
    }

    /// The same polynomial with its constant term removed.
    pub fn without_constant(&self) -> Self {
        let mut p = self.clone();
        p.terms.remove(&Monomial::unit());
        p
    }

    /// Whether the polynomial is a constant (no key appears).
    pub fn is_constant(&self) -> bool {
        self.terms.keys().all(Monomial::is_unit)
    }

    /// Every `(monomial, coefficient)` pair, in a deterministic order.
    pub fn terms(&self) -> impl Iterator<Item = (&Monomial<K>, i128)> {
        self.terms.iter().map(|(m, c)| (m, *c))
    }

    /// `self + other`.
    pub fn add(&self, other: &Self) -> Option<Self> {
        let mut sum = self.clone();
        for (m, c) in &other.terms {
            sum.accumulate(m.clone(), *c)?;
        }
        Some(sum)
    }

    /// `self - other`.
    pub fn sub(&self, other: &Self) -> Option<Self> {
        self.add(&other.scale(-1)?)
    }

    /// `factor · self`.
    pub fn scale(&self, factor: i128) -> Option<Self> {
        let mut out = Self::zero();
        for (m, c) in &self.terms {
            out.accumulate(m.clone(), c.checked_mul(factor)?)?;
        }
        Some(out)
    }

    /// `self · other`, distributing every pair of terms.
    pub fn mul(&self, other: &Self) -> Option<Self> {
        let mut out = Self::zero();
        for (ma, ca) in &self.terms {
            for (mb, cb) in &other.terms {
                out.accumulate(ma.times(mb)?, ca.checked_mul(*cb)?)?;
            }
        }
        Some(out)
    }

    /// `self · 2^shift`.
    pub fn shl(&self, shift: u32) -> Option<Self> {
        let factor = 1i128.checked_shl(shift).filter(|f| *f <= COEFF_BOUND)?;
        self.scale(factor)
    }

    fn accumulate(&mut self, monomial: Monomial<K>, coefficient: i128) -> Option<()> {
        let entry = self.terms.entry(monomial.clone()).or_insert(0);
        let next = entry.checked_add(coefficient)?;
        if next.unsigned_abs() > COEFF_BOUND.unsigned_abs() {
            return None;
        }
        if next == 0 {
            self.terms.remove(&monomial);
        } else {
            *entry = next;
        }
        (self.terms.len() <= MAX_TERMS).then_some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_poly_add_cancels_to_zero() {
        let x = Poly::key('x');
        assert_eq!(x.sub(&x), Some(Poly::zero()));
    }

    #[test]
    fn test_poly_mul_distributes_and_sorts_monomials() {
        let x = Poly::key('x');
        let y = Poly::key('y');
        let xy = x.add(&Poly::constant(8).unwrap()).unwrap().mul(&y).unwrap();
        let yx = y.mul(&x).unwrap().add(&y.scale(8).unwrap()).unwrap();
        assert_eq!(xy, yx);
    }

    #[test]
    fn test_poly_coefficient_past_the_bound_is_refused() {
        let big = Poly::<char>::constant(COEFF_BOUND).unwrap();
        assert_eq!(big.scale(2), None);
        assert_eq!(Poly::key('x').shl(101), None);
    }

    #[test]
    fn test_poly_degree_past_the_cap_is_refused() {
        let x = Poly::key('x');
        let x4 = x.mul(&x).unwrap().mul(&x).unwrap().mul(&x).unwrap();
        assert_eq!(x4.mul(&x), None);
    }
}
