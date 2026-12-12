//! The door every configuration passes before it reaches the renderer.
//!
//! A `[fmt]` value is a number the project wrote: a zero width breaks every
//! group, an enormous indent writes gigabytes of spaces, and a manifest the
//! loader refused must not silently become the defaults (the file would be
//! rewritten under a style nobody chose). The checks sit here, where the
//! value enters, and a refusal is a [`FmtConfigError`] value.
//!
//! Entry: a folded [`FmtConfig`], or a file whose project owns the config.
//! Exit: a config whose widths sit inside the named bounds, or the typed
//! refusal.

use std::fmt::{self, Display, Formatter};
use std::path::{Path, PathBuf};

use crate::config::FmtConfig;

/// Widest line the formatter accepts, in columns.
pub const MAX_LINE_COLUMNS: usize = 1000;
/// Widest indent step the formatter accepts, in columns.
pub const MAX_INDENT_COLUMNS: usize = 16;
/// Most consecutive blank lines a project may ask to keep.
pub const MAX_BLANK_LINES_CAP: usize = 16;

/// Why a configuration was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FmtConfigError {
    /// The project's `axle.toml` does not load, so the `[fmt]` table the file
    /// is meant to follow is unknown.
    ManifestUnreadable {
        /// The manifest that was refused.
        manifest: PathBuf,
        /// The loader's wording of the refusal.
        message: String,
    },
    /// `[fmt] use_sort` names a spelling the formatter does not know.
    UseSort {
        /// The refusal, naming the key and the accepted spellings.
        message: String,
    },
    /// A numeric key lies outside its accepted range.
    OutOfRange {
        /// The `[fmt]` key.
        key: &'static str,
        /// The value the project wrote.
        value: usize,
        /// Smallest accepted value.
        min: usize,
        /// Largest accepted value.
        max: usize,
    },
}

impl Display for FmtConfigError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            FmtConfigError::ManifestUnreadable { manifest, message } => {
                write!(f, "{}: {message}", manifest.display())
            }
            FmtConfigError::UseSort { message } => write!(f, "{message}"),
            FmtConfigError::OutOfRange {
                key,
                value,
                min,
                max,
            } => write!(f, "[fmt] {key} = {value} is outside {min}..={max}"),
        }
    }
}

impl std::error::Error for FmtConfigError {}

fn check_range(
    key: &'static str,
    value: usize,
    min: usize,
    max: usize,
) -> Result<usize, FmtConfigError> {
    match (min..=max).contains(&value) {
        true => Ok(value),
        false => Err(FmtConfigError::OutOfRange {
            key,
            value,
            min,
            max,
        }),
    }
}

/// A line width that passed the range check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Columns {
    value: usize,
}

impl Columns {
    /// Accept `value` when it lies in `1..=MAX_LINE_COLUMNS`.
    pub fn new(value: usize) -> Result<Self, FmtConfigError> {
        check_range("max_line_width", value, 1, MAX_LINE_COLUMNS).map(|value| Columns { value })
    }

    /// The width in columns.
    pub fn get(self) -> usize {
        self.value
    }
}

/// An indent step that passed the range check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndentWidth {
    value: usize,
}

impl IndentWidth {
    /// Accept `value` when it lies in `1..=MAX_INDENT_COLUMNS`.
    pub fn new(value: usize) -> Result<Self, FmtConfigError> {
        check_range("indent_width", value, 1, MAX_INDENT_COLUMNS).map(|value| IndentWidth { value })
    }

    /// The step in columns.
    pub fn get(self) -> usize {
        self.value
    }
}

impl FmtConfig {
    /// This config when every numeric key is inside its bound; the first key
    /// outside it otherwise.
    pub fn validated(self) -> Result<FmtConfig, FmtConfigError> {
        Columns::new(self.max_line_width)?;
        IndentWidth::new(self.indent_width)?;
        check_range(
            "max_blank_lines",
            self.max_blank_lines,
            0,
            MAX_BLANK_LINES_CAP,
        )?;
        check_range(
            "single_line_if_max_width",
            self.single_line_if_max_width,
            0,
            MAX_LINE_COLUMNS,
        )?;
        Ok(self)
    }
}

/// The validated config the project owning `file` resolves to.
///
/// Unlike [`axle_project::model::discover`], which degrades a malformed manifest to
/// an empty `[fmt]` table so analysis keeps working, this refuses: a file is
/// never reformatted under defaults its own project did not choose.
pub fn config_for_file(file: &Path) -> Result<FmtConfig, FmtConfigError> {
    if let Some(fault) = axle_project::model::manifest_fault(file) {
        return Err(FmtConfigError::ManifestUnreadable {
            manifest: fault.manifest,
            message: fault.message,
        });
    }
    FmtConfig::for_project(&axle_project::model::discover(file))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(edit: impl FnOnce(&mut FmtConfig)) -> Result<FmtConfig, FmtConfigError> {
        let mut cfg = FmtConfig::default();
        edit(&mut cfg);
        cfg.validated()
    }

    #[test]
    fn test_validated_default_config_passes() {
        assert!(FmtConfig::default().validated().is_ok());
    }

    #[test]
    fn test_validated_refuses_zero_and_huge_width() {
        for width in [0, MAX_LINE_COLUMNS + 1, usize::MAX] {
            let err = with(|c| c.max_line_width = width).expect_err("out of range");
            assert!(matches!(
                err,
                FmtConfigError::OutOfRange {
                    key: "max_line_width",
                    ..
                }
            ));
        }
    }

    #[test]
    fn test_validated_refuses_zero_and_huge_indent() {
        for width in [0, MAX_INDENT_COLUMNS + 1, 1_000_000_000] {
            assert!(with(|c| c.indent_width = width).is_err());
        }
        assert!(with(|c| c.indent_width = MAX_INDENT_COLUMNS).is_ok());
    }

    #[test]
    fn test_validated_refuses_unbounded_blank_lines() {
        assert!(with(|c| c.max_blank_lines = MAX_BLANK_LINES_CAP + 1).is_err());
        assert!(with(|c| c.max_blank_lines = 0).is_ok());
    }

    #[test]
    fn test_out_of_range_message_names_the_key_and_the_bounds() {
        let err = Columns::new(0).expect_err("zero is refused");
        let text = err.to_string();
        assert!(
            text.contains("max_line_width") && text.contains("1..=1000"),
            "{text}"
        );
    }
}
