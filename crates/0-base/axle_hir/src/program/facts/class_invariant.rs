//! [`HirClassInvariant`] — a verified relation among a class's own fields.
//!
//! A container's internal `self.data[slot]` is in bounds not because of anything
//! visible at the access, but because of a property the class maintains across
//! *every* method: `len <= cap`, `cap == data.length`, `cap >= 1`. That property
//! is what `axle_sema`'s relational engine derives from the constructor and then
//! proves every method re-establishes.
//!
//! **Why it is published on the program.** The derivation is an assume-guarantee
//! fixpoint over every method of the class — the most expensive thing the engine
//! does, and one no pass may repeat. Stamping it makes it a fact about the class
//! that any pass can read, and gives the value somewhere to live other than one
//! analysis's local `HashMap`.
//!
//! **It survives monomorphisation.** An edge names *field indices*, never node
//! ids or types, and a generic class's instances share its field layout. So
//! `ArrayList`'s invariant is equally true of `ArrayList<i64>` and
//! `ArrayList<string>` — unlike [`super::HirFunction::accessor`], whose payloads
//! are body subtrees and therefore cannot travel.
//!
//! **A wrong edge here is a silent out-of-bounds read**, since its consumer
//! elides a bounds check on the strength of it. Every path that could break one
//! (a method the fixpoint cannot model, a write from outside the class, a field
//! whose address escapes) must drop the edges naming that field — the analysis
//! that produces this is where those gates live.

use axle_hir_core::positions::FieldIndex;

/// One side of a class-invariant relation: a term over the class's own fields.
///
/// Deliberately narrower than the analysis's internal term vocabulary. A class
/// invariant may only relate a class to *itself*, so a term naming a local, a
/// parameter, or another object has no place here and cannot be represented.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HirFieldTerm {
    /// The constant `0`, so a positivity fact (`cap >= 1`) rides the same
    /// relation shape as a field-to-field one.
    Zero,
    /// `self.<index>` — a scalar field, by field index.
    Field(FieldIndex),
    /// `self.<index>.length` — the element count of a buffer field.
    FieldLen(FieldIndex),
}

/// A verified class invariant: `hi - lo <= bound`, holding at every method's
/// entry and re-established at every exit.
///
/// The difference form is the one the relational domain speaks, so a consumer
/// seeds it directly with no translation: `len <= cap` is
/// `Field(len) - Field(cap) <= 0`, and `cap >= 1` is `Zero - Field(cap) <= -1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HirClassInvariant {
    pub hi: HirFieldTerm,
    pub lo: HirFieldTerm,
    pub bound: i128,
}
