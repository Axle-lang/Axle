//! Sparse integer polynomials over opaque keys — the value of a loop-invariant
//! expression, in a form two expressions can be compared by.
//!
//! A key stands for a value that does not change while the loop runs (a local
//! the body never writes, a parameter, a field of an unwritten place); a
//! [`Monomial`] is a product of keys; a [`Poly`] maps each monomial to its
//! integer coefficient, the empty monomial holding the constant.
//!
//! The algebra is the ring of integers, so every identity it states holds
//! modulo `2^n` too: two expressions whose polynomials are equal compute the
//! same machine value whatever width their arithmetic wraps at.
//!
//! Every operation is **checked**. A coefficient past [`COEFF_BOUND`] or a
//! polynomial past [`MAX_TERMS`] / [`MAX_DEGREE`] is `None`, which a caller reads
//! as "this expression has no canonical form" — never as a value.

use std::collections::BTreeMap;

/// Largest coefficient magnitude a polynomial keeps. Far inside `i128`, so the
/// sum of two in-bound coefficients is exact before it is compared against the
/// bound; a product that would leave `i128` is refused by `checked_mul`, never
/// wrapped.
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
    #[must_use = "`None` is the overflow refusal"]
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
    #[must_use = "`None` is the overflow refusal"]
    pub fn add(&self, other: &Self) -> Option<Self> {
        let mut sum = self.clone();
        for (m, c) in &other.terms {
            sum.accumulate(m.clone(), *c)?;
        }
        Some(sum)
    }

    /// `self - other`.
    #[must_use = "`None` is the overflow refusal"]
    pub fn sub(&self, other: &Self) -> Option<Self> {
        self.add(&other.scale(-1)?)
    }

    /// `factor · self`.
    #[must_use = "`None` is the overflow refusal"]
    pub fn scale(&self, factor: i128) -> Option<Self> {
        let mut out = Self::zero();
        for (m, c) in &self.terms {
            out.accumulate(m.clone(), c.checked_mul(factor)?)?;
        }
        Some(out)
    }

    /// `self · other`, distributing every pair of terms.
    #[must_use = "`None` is the overflow refusal"]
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
    #[must_use = "`None` is the overflow refusal"]
    pub fn shl(&self, shift: u32) -> Option<Self> {
        self.scale(power_of_two_factor(shift)?)
    }

    /// Adds `coefficient` to `monomial`'s term. A refusal leaves `self`
    /// exactly as it was, so a caller that keeps the value after `None` holds
    /// no half-applied term.
    fn accumulate(&mut self, monomial: Monomial<K>, coefficient: i128) -> Option<()> {
        let held = self.terms.get(&monomial).copied().unwrap_or(0);
        let next = held.checked_add(coefficient)?;
        if next.unsigned_abs() > COEFF_BOUND.unsigned_abs() {
            return None;
        }
        let grows = held == 0 && next != 0;
        if grows && self.terms.len() >= MAX_TERMS {
            return None;
        }
        match next {
            0 => self.terms.remove(&monomial),
            _ => self.terms.insert(monomial, next),
        };
        Some(())
    }
}

/// `2^shift` as a multiplier, or `None` when it passes [`COEFF_BOUND`] — which
/// also keeps `2^127` from reading as the negative `i128::MIN`.
pub(super) fn power_of_two_factor(shift: u32) -> Option<i128> {
    1i128
        .checked_shl(shift)
        .filter(|f| f.unsigned_abs() <= COEFF_BOUND.unsigned_abs())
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

    /// Reddens if `accumulate` inserts before it refuses: the refused call would
    /// leave a zero-coefficient term for the new monomial behind.
    #[test]
    fn test_poly_refused_accumulate_leaves_the_polynomial_unchanged() {
        let mut poly = Poly::key('y');
        let before = poly.clone();
        let x = Poly::key('x');
        let monomial = x.terms().next().unwrap().0.clone();
        assert_eq!(poly.accumulate(monomial, COEFF_BOUND + 1), None);
        assert_eq!(poly, before);
    }

    #[test]
    fn test_poly_shl_matches_scale_by_the_power_of_two() {
        let x = Poly::key('x');
        assert_eq!(x.shl(3), x.scale(8));
        assert_eq!(power_of_two_factor(128), None);
    }

    #[test]
    fn test_poly_degree_past_the_cap_is_refused() {
        let x = Poly::key('x');
        let x4 = x.mul(&x).unwrap().mul(&x).unwrap().mul(&x).unwrap();
        assert_eq!(x4.mul(&x), None);
    }

    #[test]
    fn test_poly_constant_admits_the_bound_and_refuses_one_past_it() {
        assert!(Poly::<char>::constant(COEFF_BOUND).is_some());
        assert!(Poly::<char>::constant(-COEFF_BOUND).is_some());
        assert_eq!(Poly::<char>::constant(COEFF_BOUND + 1), None);
        assert_eq!(Poly::<char>::constant(i128::MIN), None);
    }

    #[test]
    fn test_poly_add_stops_exactly_at_the_coefficient_bound() {
        let just_under = Poly::<char>::constant(COEFF_BOUND - 1).unwrap();
        let one = Poly::<char>::constant(1).unwrap();
        assert_eq!(just_under.add(&one), Poly::<char>::constant(COEFF_BOUND));
        let at_bound = Poly::<char>::constant(COEFF_BOUND).unwrap();
        assert_eq!(at_bound.add(&one), None);
    }

    #[test]
    fn test_poly_cancelled_term_frees_its_slot_before_the_term_cap_is_judged() {
        let mut full = Poly::<u32>::zero();
        for key in 0..MAX_TERMS as u32 {
            full = full
                .add(&Poly::<u32>::key(key))
                .expect("under the term cap");
        }
        assert_eq!(full.terms().count(), MAX_TERMS);
        let fresh = Poly::<u32>::key(MAX_TERMS as u32);
        assert_eq!(full.add(&fresh), None, "a new term past the cap is refused");
        let cancel_first = Poly::<u32>::key(0).scale(-1).expect("in bound");
        let freed = full.add(&cancel_first).and_then(|p| p.add(&fresh));
        assert!(freed.is_some(), "cancelling a term frees its slot");
    }

    #[test]
    fn test_poly_degree_at_the_cap_is_kept_and_the_next_product_is_refused() {
        let x = Poly::<char>::key('x');
        let x2 = x.mul(&x).expect("degree 2");
        let x4 = x2.mul(&x2).expect("degree 4 is the cap");
        assert!(
            x4.mul(&Poly::<char>::constant(2).unwrap()).is_some(),
            "a constant factor leaves the degree alone"
        );
        assert_eq!(x4.mul(&Poly::<char>::key('y')), None, "degree 5 is refused");
    }

    #[test]
    fn test_poly_sub_is_the_negation_of_the_reversed_sub() {
        let a = Poly::<char>::key('x')
            .scale(3)
            .unwrap()
            .add(&Poly::<char>::constant(5).unwrap())
            .unwrap();
        let b = Poly::<char>::key('y')
            .sub(&Poly::<char>::constant(2).unwrap())
            .unwrap();
        let forward = a.sub(&b).unwrap();
        let backward = b.sub(&a).unwrap();
        assert_eq!(forward.add(&backward), Some(Poly::<char>::zero()));
    }

    #[test]
    fn test_poly_mul_is_commutative_and_the_zero_polynomial_absorbs() {
        let a = Poly::<char>::key('x')
            .add(&Poly::<char>::constant(1).unwrap())
            .unwrap();
        let b = Poly::<char>::key('y')
            .sub(&Poly::<char>::constant(3).unwrap())
            .unwrap();
        assert_eq!(a.mul(&b), b.mul(&a));
        assert_eq!(a.mul(&Poly::<char>::zero()), Some(Poly::<char>::zero()));
    }

    #[test]
    fn test_poly_constant_term_and_without_constant_split_the_polynomial() {
        let scaled = Poly::<char>::key('x').scale(2).unwrap();
        let p = scaled.add(&Poly::<char>::constant(7).unwrap()).unwrap();
        assert_eq!(p.constant_term(), 7);
        assert_eq!(p.without_constant().constant_term(), 0);
        assert!(!p.without_constant().is_constant());
        assert!(Poly::<char>::zero().is_constant());
    }

    #[test]
    fn test_poly_shl_is_scaling_by_a_power_of_two_and_keeps_the_bound_edge() {
        let x = Poly::<char>::key('x');
        assert_eq!(x.shl(3), x.scale(8));
        assert_eq!(x.shl(0), Some(x.clone()));
        assert!(x.shl(100).is_some(), "2^100 is the bound itself");
    }
}
