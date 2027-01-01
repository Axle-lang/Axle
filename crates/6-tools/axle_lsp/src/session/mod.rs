//! Per-document session state: the document store, the analysis it carries,
//! position conversions, import resolution and the stdlib surface.

pub mod analysis;
pub(crate) mod code_tokens;
pub(crate) mod conversions;
pub mod document;
pub(crate) mod imports;
pub mod stdlib;
pub(crate) mod text_change;
pub(crate) mod word;
