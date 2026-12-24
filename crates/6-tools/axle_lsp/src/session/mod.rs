//! Per-document session state: the document store, the analysis it carries,
//! position conversions, import resolution, the stdlib surface and memory facts.

pub mod analysis;
pub(crate) mod conversions;
pub mod document;
pub(crate) mod imports;
pub(crate) mod memory;
pub mod stdlib;
pub(crate) mod text_change;
pub(crate) mod word;
