//! Boolean type predicates on [`HirType`] — the "is this a …?" half of the type
//! model, split by question: [`scalar`] (integers, floats, value primitives),
//! [`pointer`] (non-null, slot contents, loaded alignment), [`storage`] (arrays,
//! handles, SSA fit), [`ownership`] (teardown, refcount, freeable) and
//! [`contents`] (recursive walks).
//!
//! Entry invariant: the input is a fully-resolved `HirType` (no `Inferred`).
//! Exit invariant: every predicate is a total `match` over the enum with no
//! wildcard, so adding a variant breaks compilation here and forces an explicit
//! verdict; a new variant cannot silently default to `false` and slip a fact
//! past a shape decision. Sibling of [`super::dimension`] (ABI / size / layout
//! classification).

mod contents;
mod ownership;
mod pointer;
mod scalar;
mod storage;
#[cfg(test)]
mod tests;

pub use ownership::EnumPayloadDrop;
