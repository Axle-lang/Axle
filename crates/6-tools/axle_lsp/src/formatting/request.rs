//! The formatting request and its verdict.
//!
//! Entry: an owned snapshot of the buffer plus what the client asked for. Exit:
//! an outcome that distinguishes "already formatted" from "here are the edits"
//! from "refused, and why" — the three answers a silent `None` used to merge.

use std::ops::Range as ByteRange;
use std::path::PathBuf;

use ropey::Rope;
use tower_lsp::lsp_types::{FormattingOptions, Range, TextEdit};

use axle_fmt::{FmtConfig, FmtError};

use crate::session::conversions::position_to_offset;

/// Widest client tab size honoured. A larger value is a client mistake the
/// formatter must not turn into a layout nobody asked for.
pub const MAX_CLIENT_TAB_SIZE: u32 = 16;

/// How the client indents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Indentation {
    /// Spaces, `tab_size` per level.
    Spaces,
    /// Hard tabs.
    Tabs,
}

/// The indentation preference a client sends with a formatting request.
///
/// It applies only to a buffer with no project: a project's `[fmt]` table is the
/// team's choice and outranks one editor's setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientFormatting {
    /// Columns per indent level the client displays.
    pub tab_size: u32,
    /// Spaces or tabs.
    pub indentation: Indentation,
}

impl ClientFormatting {
    /// The preference carried by a request's `options`.
    pub fn from_options(options: &FormattingOptions) -> Self {
        let indentation = match options.insert_spaces {
            true => Indentation::Spaces,
            false => Indentation::Tabs,
        };
        Self {
            tab_size: options.tab_size,
            indentation,
        }
    }

    /// `config` with this preference folded in. A tab size outside
    /// `1..=MAX_CLIENT_TAB_SIZE` leaves the configured width alone.
    pub(crate) fn applied_to(self, mut config: FmtConfig) -> FmtConfig {
        if (1..=MAX_CLIENT_TAB_SIZE).contains(&self.tab_size) {
            config.indent_width = self.tab_size as usize;
        }
        config.use_tabs = matches!(self.indentation, Indentation::Tabs);
        config
    }
}

/// What part of the document to format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatScope {
    /// The whole document.
    Document,
    /// The hunks that touch this range.
    Range(Range),
}

/// An owned snapshot of a buffer to format.
#[derive(Debug)]
pub struct FormatRequest {
    /// The buffer text.
    pub text: String,
    /// The buffer rope the edit positions are expressed against; it holds `text`.
    pub rope: Rope,
    /// The file's path, `None` for a buffer with no file behind it.
    pub path: Option<PathBuf>,
    /// The client's indentation preference.
    pub client: ClientFormatting,
    /// Whole document or one range.
    pub scope: FormatScope,
}

impl FormatRequest {
    /// The byte range a range request addresses; `None` for the whole document.
    pub(super) fn selection_bytes(&self) -> Result<Option<ByteRange<usize>>, FormatRefusal> {
        let FormatScope::Range(range) = self.scope else {
            return Ok(None);
        };
        let start = position_to_offset(&self.rope, range.start);
        let end = position_to_offset(&self.rope, range.end);
        match (start, end) {
            (Some(start), Some(end)) if start <= end => Ok(Some(start as usize..end as usize)),
            _ => Err(FormatRefusal::RangeOutsideDocument),
        }
    }
}

/// The verdict of one formatting request.
#[must_use = "a refusal must reach the client"]
#[derive(Debug)]
pub enum FormatOutcome {
    /// The text (or the requested range) is already formatted.
    Unchanged,
    /// The minimal edits that format it.
    Edits(Vec<TextEdit>),
    /// The formatter declined.
    Refused(FormatRefusal),
}

/// Why the formatter declined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatRefusal {
    /// The project's `[fmt]` table could not be read; formatting under another
    /// style would rewrite the file against the project's choice.
    Config {
        /// The manifest reader's message, naming the key.
        message: String,
    },
    /// The buffer does not lex or parse, so the formatter will not guess.
    Source {
        /// The first front-end error.
        message: String,
        /// How many errors the front end reported.
        count: usize,
    },
    /// The formatter could not prove it kept the program (identity, a fixed
    /// point or its budget), so the buffer is left as written.
    Unproven {
        /// The formatter's own account of what it could not prove.
        message: String,
    },
    /// The requested range lies outside the document or is reversed.
    RangeOutsideDocument,
    /// An edit boundary has no editor position in the buffer.
    EditOutsideDocument,
}

impl FormatRefusal {
    /// The refusal for a buffer whose front end reported `errors`: the first
    /// one named, the rest counted.
    pub(super) fn from_source_errors(errors: &[FmtError]) -> Self {
        FormatRefusal::Source {
            message: errors
                .first()
                .map_or_else(|| "unknown error".to_string(), ToString::to_string),
            count: errors.len(),
        }
    }

    /// The sentence shown to the user.
    pub fn message(&self) -> String {
        match self {
            FormatRefusal::Config { message } => {
                format!("Formatting refused: the project's [fmt] settings are invalid: {message}")
            }
            FormatRefusal::Source { message, count } => format!(
                "Formatting refused: the file does not parse ({count} error(s)); first: {message}"
            ),
            FormatRefusal::Unproven { message } => {
                format!("Formatting refused: the result could not be proven safe: {message}")
            }
            FormatRefusal::RangeOutsideDocument => {
                "Formatting refused: the requested range lies outside the document.".to_string()
            }
            FormatRefusal::EditOutsideDocument => {
                "Formatting refused: a change could not be placed in the document.".to_string()
            }
        }
    }
}
