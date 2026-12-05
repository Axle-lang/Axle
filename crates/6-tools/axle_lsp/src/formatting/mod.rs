//! Formatting: `textDocument/formatting` and `textDocument/rangeFormatting`
//! over `axle_fmt`.
//!
//! The formatter is a whole-file engine, so both requests format the file and
//! answer with the *difference* from the buffer: one [`lsp_types::TextEdit`]
//! per changed hunk, never a whole-document replacement. A range request keeps
//! the hunks that touch the range. A formatter that declines (an unparsable
//! buffer, a `[fmt]` table it cannot read) is a [`FormatRefusal`] value the
//! handler reports to the client, not an empty answer.
//!
//! The work is pure over an owned [`FormatRequest`], so the handler runs it on a
//! blocking thread with no document lock held.
//!
//! [`lsp_types::TextEdit`]: tower_lsp::lsp_types::TextEdit

mod config;
mod edits;
mod handler;
mod request;
mod run;

pub use request::{
    ClientFormatting, FormatOutcome, FormatRefusal, FormatRequest, FormatScope, Indentation,
    MAX_CLIENT_TAB_SIZE,
};
pub use run::format_document;
